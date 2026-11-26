//! Page-level parallel batch processing (throughput mode for servers).
//!
//! Tesseract processes the pages of a document one after another; the layout analysis of a page
//! (roughly half of the page time) is mostly sequential, so in-page threads scale poorly (measured: 8
//! threads give ~2.3x on one page). Recognizing **several pages at once, one thread each**, scales
//! almost linearly with the cores instead (x86-64 server: 8 processes x 1 thread = 2.8x the throughput of
//! 1 process x 8 threads). This module does that inside one process, sharing the loaded model:
//!
//! - [`ordered_each`]: the generic executor — `workers` threads pull inputs from a (lazy) source,
//!   process them, and the calling thread consumes the results **strictly in input order** (with a
//!   bounded look-ahead window, so memory stays at ~`window` pages). The output is therefore
//!   independent of the number of workers.
//! - [`Engine::recognize_pages`] / [`MultiEngine::recognize_pages`]: all pages, results in order.
//! - [`Engine::recognize_pages_each`] / [`MultiEngine::recognize_pages_each`]: streaming variant (the
//!   callback receives each page in order as soon as it and all earlier pages are done).
//!
//! Every page is recognized exactly as by `Engine::recognize_page` / `recognize_page_multi` with the
//! same [`PageOptions`] (recognition state is per page: sessions are created per page, the multi-language
//! "most recently used language" is reset at page start), so the results are identical to a sequential
//! run. The model is shared (`Engine`/`MultiEngine` are `Sync`); only per-page buffers are per worker.
//!
//! Thread budget: `jobs` is the number of cores to use (0 = [`auto_jobs`]). With `W = min(jobs, pages)`
//! workers each worker gets `jobs / W` in-page threads (so a long document runs `jobs` x 1 thread, a
//! 2-page document 2 x `jobs/2`).
use crate::engine::Engine;
use crate::error::{Error, Result};
use crate::image::ImageRef;
use crate::multilang::MultiEngine;
use crate::page::api::PageOptions;
use crate::result::Page;
use std::collections::BTreeMap;
use std::sync::{Condvar, Mutex};

/// Number of physical cores (SMT siblings counted once), at most the number of CPUs this process may run
/// on (`available_parallelism`: affinity mask / cgroup quota). Falls back to `available_parallelism`.
pub fn physical_cores() -> usize {
    let avail = std::thread::available_parallelism().map_or(1, |n| n.get());
    os_physical_cores().map_or(avail, |p| p.clamp(1, avail))
}

#[cfg(target_os = "macos")]
fn os_physical_cores() -> Option<usize> {
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const std::ffi::c_char,
            oldp: *mut std::ffi::c_void,
            oldlenp: *mut usize,
            newp: *mut std::ffi::c_void,
            newlen: usize,
        ) -> i32;
    }
    let mut v: i32 = 0;
    let mut len = std::mem::size_of::<i32>();
    // SAFETY: read-only sysctl into a correctly sized buffer
    let r = unsafe {
        sysctlbyname(
            c"hw.physicalcpu".as_ptr(),
            (&mut v as *mut i32).cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    };
    (r == 0 && v > 0).then_some(v as usize)
}

#[cfg(target_os = "linux")]
fn os_physical_cores() -> Option<usize> {
    // one entry per (package, core) among the CPUs that are online
    let online = std::fs::read_to_string("/sys/devices/system/cpu/online").ok()?;
    let mut cores = std::collections::HashSet::new();
    for cpu in parse_cpu_list(online.trim()) {
        let base = format!("/sys/devices/system/cpu/cpu{cpu}/topology");
        let core = std::fs::read_to_string(format!("{base}/core_id")).ok()?;
        let pkg =
            std::fs::read_to_string(format!("{base}/physical_package_id")).unwrap_or_default();
        cores.insert((pkg.trim().to_string(), core.trim().to_string()));
    }
    (!cores.is_empty()).then_some(cores.len())
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
fn os_physical_cores() -> Option<usize> {
    None
}

/// Linux CPU list syntax ("0-3,8,10-11").
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn parse_cpu_list(s: &str) -> Vec<usize> {
    let mut v = vec![];
    for part in s.split(',').map(str::trim).filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.parse::<usize>(), b.parse::<usize>()) {
                    v.extend(a..=b);
                }
            }
            None => v.extend(part.parse::<usize>().ok()),
        }
    }
    v
}

/// Default number of jobs (`jobs = 0` / `--jobs auto`): the physical cores ([`physical_cores`]). SMT
/// siblings add little for this workload (the int8 GEMM and the layout code both saturate a core) while
/// every extra job costs a page of memory.
pub fn auto_jobs() -> usize {
    physical_cores()
}

/// Resolves a requested job count (0 = [`auto_jobs`]) for `n` inputs (`None` = unknown):
/// `(workers, in-page threads per worker)`.
pub fn plan(jobs: usize, n: Option<usize>) -> (usize, usize) {
    let jobs = if jobs == 0 { auto_jobs() } else { jobs };
    let workers = n.map_or(jobs, |n| jobs.min(n)).max(1);
    (workers, (jobs / workers).max(1))
}

/// Parses a job count: a positive integer, or `0` / `auto` (= [`auto_jobs`], returned as 0).
pub fn parse_jobs(s: &str) -> Option<usize> {
    let s = s.trim();
    if s.eq_ignore_ascii_case("auto") {
        return Some(0);
    }
    s.parse::<usize>().ok()
}

struct State<I, R> {
    source: I,
    /// index of the next input to pull
    next: usize,
    /// number of results consumed by the caller
    consumed: usize,
    /// source exhausted (then `next` is the total)
    exhausted: bool,
    stop: bool,
    done: BTreeMap<usize, std::thread::Result<R>>,
}

/// Ordered parallel map over a lazy source. `workers` threads pull items from `source` (one at a time,
/// under a lock) and run `work(index, item)`; the calling thread passes the results to `consume` in input
/// order. At most `window` results are pulled ahead of the consumer (memory bound; at least `workers`).
/// If `consume` returns `false` no further items are pulled, the workers finish their current item and
/// `false` is returned. A panic in `work` is re-raised on the calling thread when its result is due.
/// With `workers <= 1` everything runs on the calling thread, item by item (pull, work, consume).
pub fn ordered_each<I, S, R>(
    source: I,
    workers: usize,
    window: usize,
    work: impl Fn(usize, S) -> R + Sync,
    mut consume: impl FnMut(usize, R) -> bool,
) -> bool
where
    I: Iterator<Item = S> + Send,
    S: Send,
    R: Send,
{
    if workers <= 1 {
        for (i, s) in source.enumerate() {
            if !consume(i, work(i, s)) {
                return false;
            }
        }
        return true;
    }
    let window = window.max(workers);
    // several workers in one address space: no transparent-huge-page faults while they run
    // (`platform::thp_policy`, CLI default)
    let _thp = crate::platform::batch_thp_scope(workers);
    let st = Mutex::new(State {
        source,
        next: 0,
        consumed: 0,
        exhausted: false,
        stop: false,
        done: BTreeMap::new(),
    });
    let cv = Condvar::new();
    let lock = || st.lock().unwrap_or_else(|e| e.into_inner());
    std::thread::scope(|sc| {
        for w in 0..workers {
            let (cv, work) = (&cv, &work);
            sc.spawn(move || {
                crate::platform::batch_worker_start(w, workers);
                loop {
                    let (i, s) = {
                        let mut g = lock();
                        while !g.stop && !g.exhausted && g.next >= g.consumed + window {
                            g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                        }
                        if g.stop || g.exhausted {
                            return;
                        }
                        match g.source.next() {
                            Some(s) => {
                                g.next += 1;
                                (g.next - 1, s)
                            }
                            None => {
                                g.exhausted = true;
                                cv.notify_all();
                                return;
                            }
                        }
                    };
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(i, s)));
                    lock().done.insert(i, r);
                    cv.notify_all();
                }
            });
        }
        let mut k = 0;
        loop {
            let r = {
                let mut g = lock();
                loop {
                    if let Some(r) = g.done.remove(&k) {
                        break Some(r);
                    }
                    if g.exhausted && k >= g.next {
                        break None;
                    }
                    g = cv.wait(g).unwrap_or_else(|e| e.into_inner());
                }
            };
            let Some(r) = r else { return true };
            let ok = match r {
                Ok(r) => consume(k, r),
                Err(p) => {
                    lock().stop = true;
                    cv.notify_all();
                    std::panic::resume_unwind(p);
                }
            };
            k += 1;
            {
                let mut g = lock();
                g.consumed = k;
                if !ok {
                    g.stop = true;
                }
            }
            cv.notify_all();
            if !ok {
                return false;
            }
        }
    })
}

/// Look-ahead window for page batches (pages pulled ahead of the in-order consumer). Workers stall when
/// a slow page blocks the consumer and the window is used up, so a larger window keeps them busy when
/// page times vary; but every finished page waiting for its turn is held in memory. `light`: finished
/// results are small (recognition result only, the image already dropped) -> 8 pages per worker,
/// otherwise 2. `TESSEROXIDE_BATCH_WINDOW=k` forces k pages per worker.
pub fn page_window(workers: usize, light: bool) -> usize {
    static K: std::sync::OnceLock<Option<usize>> = std::sync::OnceLock::new();
    let k = K.get_or_init(|| {
        std::env::var("TESSEROXIDE_BATCH_WINDOW")
            .ok()
            .and_then(|v| v.trim().parse().ok())
            .filter(|&k| k > 0)
    });
    workers * k.unwrap_or(if light { 8 } else { 2 })
}

fn page_result(r: std::thread::Result<Result<Page>>) -> Result<Page> {
    r.unwrap_or_else(|p| {
        let m = p
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| p.downcast_ref::<String>().cloned());
        Err(Error::Panic(m.unwrap_or_else(|| "unknown panic".into())))
    })
}

impl Engine {
    /// Recognizes several pages in parallel (`jobs` cores, 0 = [`auto_jobs`]; see the module doc for the
    /// thread split). Results in input order, each identical to [`Engine::recognize_page`] with `opt`
    /// (`opt.threads` is replaced by the per-worker budget). A panic on one page becomes that page's
    /// `Err(Error::Panic)`.
    pub fn recognize_pages<T>(
        &self,
        imgs: &[T],
        opt: &PageOptions,
        jobs: usize,
    ) -> Vec<Result<Page>>
    where
        T: Sync,
        for<'a> &'a T: Into<ImageRef<'a>>,
    {
        let (workers, threads) = plan(jobs, Some(imgs.len()));
        let opt = PageOptions {
            threads,
            ..opt.clone()
        };
        collect_pages(imgs, workers, |img: &T| self.recognize_page(img, &opt))
    }

    /// Streaming variant of [`Engine::recognize_pages`]: images are pulled lazily from `inputs` and
    /// `on_page(index, image, result)` is called in input order (stop by returning `false`). At most ~2
    /// pages per worker are in flight. Returns `false` if stopped by `on_page`.
    pub fn recognize_pages_each<I, T>(
        &self,
        inputs: I,
        opt: &PageOptions,
        jobs: usize,
        on_page: impl FnMut(usize, T, Result<Page>) -> bool,
    ) -> bool
    where
        I: IntoIterator<Item = T>,
        I::IntoIter: Send,
        T: Send,
        for<'a> &'a T: Into<ImageRef<'a>>,
    {
        let it = inputs.into_iter();
        let n = match it.size_hint() {
            (lo, Some(hi)) if lo == hi => Some(lo),
            _ => None,
        };
        let (workers, threads) = plan(jobs, n);
        let opt = PageOptions {
            threads,
            ..opt.clone()
        };
        each_page(
            it,
            workers,
            |img: &T| self.recognize_page(img, &opt),
            on_page,
        )
    }
}

impl MultiEngine {
    /// [`Engine::recognize_pages`] for multi-language (`-l a+b`) recognition
    /// (`page::api::recognize_page_multi`).
    pub fn recognize_pages<T>(
        &self,
        imgs: &[T],
        opt: &PageOptions,
        jobs: usize,
    ) -> Vec<Result<Page>>
    where
        T: Sync,
        for<'a> &'a T: Into<ImageRef<'a>>,
    {
        let (workers, threads) = plan(jobs, Some(imgs.len()));
        let opt = PageOptions {
            threads,
            ..opt.clone()
        };
        collect_pages(imgs, workers, |img: &T| {
            crate::page::api::recognize_page_multi(self, img.into(), &opt)
        })
    }

    /// [`Engine::recognize_pages_each`] for multi-language recognition.
    pub fn recognize_pages_each<I, T>(
        &self,
        inputs: I,
        opt: &PageOptions,
        jobs: usize,
        on_page: impl FnMut(usize, T, Result<Page>) -> bool,
    ) -> bool
    where
        I: IntoIterator<Item = T>,
        I::IntoIter: Send,
        T: Send,
        for<'a> &'a T: Into<ImageRef<'a>>,
    {
        let it = inputs.into_iter();
        let n = match it.size_hint() {
            (lo, Some(hi)) if lo == hi => Some(lo),
            _ => None,
        };
        let (workers, threads) = plan(jobs, n);
        let opt = PageOptions {
            threads,
            ..opt.clone()
        };
        each_page(
            it,
            workers,
            |img: &T| crate::page::api::recognize_page_multi(self, img.into(), &opt),
            on_page,
        )
    }
}

/// Shared driver of the `recognize_pages` variants (slice input).
fn collect_pages<T: Sync>(
    imgs: &[T],
    workers: usize,
    rec: impl Fn(&T) -> Result<Page> + Sync,
) -> Vec<Result<Page>> {
    let mut out = Vec::with_capacity(imgs.len());
    each_page(
        imgs.iter(),
        workers,
        |img: &&T| rec(img),
        |_, _, r| {
            out.push(r);
            true
        },
    );
    out
}

/// Shared driver of the `recognize_pages_each` variants (panics -> `Error::Panic` per page).
fn each_page<I, T>(
    it: I,
    workers: usize,
    rec: impl Fn(&T) -> Result<Page> + Sync,
    mut on_page: impl FnMut(usize, T, Result<Page>) -> bool,
) -> bool
where
    I: Iterator<Item = T> + Send,
    T: Send,
{
    ordered_each(
        it,
        workers,
        page_window(workers, false),
        |_, img: T| {
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rec(&img)));
            (img, page_result(r))
        },
        |i, (img, r)| on_page(i, img, r),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn ordered_each_keeps_order_and_window() {
        for workers in [1, 2, 3, 8] {
            let in_flight = AtomicUsize::new(0);
            let max_seen = AtomicUsize::new(0);
            let mut got = vec![];
            let ok = ordered_each(
                0..200u32,
                workers,
                4,
                |i, x| {
                    let f = in_flight.fetch_add(1, Ordering::SeqCst) + 1;
                    max_seen.fetch_max(f, Ordering::SeqCst);
                    // uneven work so that results arrive out of order
                    std::thread::sleep(std::time::Duration::from_micros(
                        ((x * 7919) % 13) as u64 * 50,
                    ));
                    in_flight.fetch_sub(1, Ordering::SeqCst);
                    (i, x * 2)
                },
                |k, (i, v)| {
                    assert_eq!(k, i);
                    got.push(v);
                    true
                },
            );
            assert!(ok);
            assert_eq!(got, (0..200).map(|x| x * 2).collect::<Vec<_>>());
            assert!(max_seen.load(Ordering::SeqCst) <= workers.max(1));
        }
    }

    #[test]
    fn ordered_each_stops_early() {
        let pulled = AtomicUsize::new(0);
        let src = (0..1000).inspect(|_| {
            pulled.fetch_add(1, Ordering::SeqCst);
        });
        let mut seen = 0;
        let ok = ordered_each(
            src,
            4,
            8,
            |_, x: i32| x,
            |k, _| {
                seen += 1;
                k < 9
            },
        );
        assert!(!ok);
        assert_eq!(seen, 10);
        // the window bounds how far the source was read ahead of the consumer
        assert!(pulled.load(Ordering::SeqCst) <= 10 + 8);
    }

    #[test]
    fn ordered_each_propagates_panics() {
        let r = std::panic::catch_unwind(|| {
            ordered_each(
                0..50,
                3,
                6,
                |_, x: i32| if x == 17 { panic!("boom") } else { x },
                |_, _| true,
            )
        });
        assert!(r.is_err());
    }

    /// `recognize_pages` (any job count) == `recognize_page` one by one (system eng model + committed images).
    #[test]
    fn recognize_pages_matches_sequential() {
        let mut dirs: Vec<std::path::PathBuf> = std::env::var_os("TESSDATA_PREFIX")
            .map(std::path::PathBuf::from)
            .into_iter()
            .collect();
        dirs.extend(
            [
                "/opt/homebrew/share/tessdata",
                "/usr/local/share/tessdata",
                "/usr/share/tesseract-ocr/5/tessdata",
                "/usr/share/tessdata",
            ]
            .map(std::path::PathBuf::from),
        );
        let Some(model) = dirs
            .into_iter()
            .map(|d| d.join("eng.traineddata"))
            .find(|p| p.is_file())
        else {
            eprintln!("no eng.traineddata, skipped");
            return;
        };
        let engine = Engine::load(model.to_str().unwrap()).unwrap();
        let data = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data");
        // tests/data is not part of the published crate
        let Ok(dir) = std::fs::read_dir(&data) else {
            eprintln!("tests/data missing, skipped");
            return;
        };
        let mut names: Vec<_> = dir
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "png"))
            .collect();
        names.sort();
        let imgs: Vec<crate::Pix> = names
            .iter()
            .map(|p| crate::Pix::open(p.to_str().unwrap()).unwrap())
            .collect();
        for psm in [3, 6, 11] {
            let opt = PageOptions {
                psm,
                ..PageOptions::default()
            };
            let seq: Vec<String> = imgs
                .iter()
                .map(|i| format!("{:?}", engine.recognize_page(i, &opt)))
                .collect();
            for jobs in [1, 3, 8] {
                let par: Vec<String> = engine
                    .recognize_pages(&imgs, &opt, jobs)
                    .iter()
                    .map(|r| format!("{r:?}"))
                    .collect();
                assert_eq!(par, seq, "psm {psm} jobs {jobs}");
            }
            let mut streamed = vec![];
            engine.recognize_pages_each(imgs.iter().cloned(), &opt, 4, |i, _, r| {
                assert_eq!(i, streamed.len());
                streamed.push(format!("{r:?}"));
                true
            });
            assert_eq!(streamed, seq);
        }
    }

    #[test]
    fn job_planning() {
        assert_eq!(plan(8, Some(100)), (8, 1));
        assert_eq!(plan(8, Some(2)), (2, 4));
        assert_eq!(plan(3, Some(0)), (1, 3));
        assert_eq!(plan(4, None), (4, 1));
        assert!(plan(0, Some(1000)).0 >= 1);
        assert_eq!(parse_jobs("auto"), Some(0));
        assert_eq!(parse_jobs(" 6 "), Some(6));
        assert_eq!(parse_jobs("x"), None);
        assert_eq!(parse_cpu_list("0-3,8,10-11"), vec![0, 1, 2, 3, 8, 10, 11]);
        let p = physical_cores();
        assert!(p >= 1 && p <= std::thread::available_parallelism().map_or(1, |n| n.get()));
    }
}
