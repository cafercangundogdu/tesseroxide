//! Heap profile per processing stage (developer tool, feature `memprof`).
//!
//! With `--features memprof` a counting global allocator (a thin wrapper around the system allocator)
//! tracks the live heap bytes and their high-water mark. [`mark`] prints one line per stage to stderr when
//! `TESSEROXIDE_MEMPROF` is set:
//!
//! ```text
//! mem <stage>: live <MB> peak <MB> (since previous mark) total-peak <MB>
//! ```
//!
//! and resets the "since previous mark" peak, so each line shows the largest heap reached inside the stage that
//! just ended. Without the feature [`mark`] is an empty inline function (no cost, no allocator change).
//! Counters are process wide: with several worker threads the stages of different pages overlap.

#[cfg(feature = "memprof")]
mod imp {
    use std::alloc::{GlobalAlloc, Layout, System};
    use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

    pub static LIVE: AtomicUsize = AtomicUsize::new(0);
    pub static PEAK: AtomicUsize = AtomicUsize::new(0);
    pub static TOTAL_PEAK: AtomicUsize = AtomicUsize::new(0);

    pub struct Counting;

    #[inline]
    fn add(n: usize) {
        let now = LIVE.fetch_add(n, Relaxed) + n;
        PEAK.fetch_max(now, Relaxed);
        TOTAL_PEAK.fetch_max(now, Relaxed);
        if n >= BIG.load(Relaxed) {
            report_big(n);
        }
    }

    /// Allocations of at least this many bytes are reported with a backtrace
    /// (`TESSEROXIDE_MEMPROF_BIG=<MB>`; read at the first [`super::mark`]).
    pub static BIG: AtomicUsize = AtomicUsize::new(usize::MAX);

    thread_local! {
        static IN_REPORT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    #[cold]
    fn report_big(n: usize) {
        // the backtrace allocates: guard against re-entry
        if IN_REPORT.with(|c| c.replace(true)) {
            return;
        }
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let frames: Vec<&str> = bt
            .lines()
            .filter(|l| {
                l.contains("tesseroxide::") && !l.contains("memprof") && !l.contains("alloc::")
            })
            .map(|l| {
                l.trim()
                    .trim_start_matches(|c: char| c.is_ascii_digit() || c == ':' || c == ' ')
            })
            .take(6)
            .collect();
        eprintln!(
            "mem big alloc {:.1} MB (live {:.1}): {}",
            n as f64 / 1048576.0,
            LIVE.load(Relaxed) as f64 / 1048576.0,
            frames.join(" <- ")
        );
        IN_REPORT.with(|c| c.set(false));
    }

    // SAFETY: every call is forwarded unchanged to `System`; only counters are updated.
    unsafe impl GlobalAlloc for Counting {
        unsafe fn alloc(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc(l) };
            if !p.is_null() {
                add(l.size());
            }
            p
        }
        unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 {
            let p = unsafe { System.alloc_zeroed(l) };
            if !p.is_null() {
                add(l.size());
            }
            p
        }
        unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
            unsafe { System.dealloc(p, l) };
            LIVE.fetch_sub(l.size(), Relaxed);
        }
        unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
            let q = unsafe { System.realloc(p, l, new) };
            if !q.is_null() {
                LIVE.fetch_sub(l.size(), Relaxed);
                add(new);
            }
            q
        }
    }

    #[global_allocator]
    static ALLOC: Counting = Counting;
}

/// Live heap bytes (0 without the `memprof` feature).
#[inline]
pub fn live() -> usize {
    #[cfg(feature = "memprof")]
    return imp::LIVE.load(std::sync::atomic::Ordering::Relaxed);
    #[cfg(not(feature = "memprof"))]
    0
}

/// Ends a stage: prints the live heap and the peak since the previous mark (see the module note).
#[inline]
pub fn mark(_stage: &str) {
    #[cfg(feature = "memprof")]
    {
        use std::sync::OnceLock;
        use std::sync::atomic::Ordering::Relaxed;
        static ON: OnceLock<bool> = OnceLock::new();
        if !*ON.get_or_init(|| {
            if let Some(mb) = std::env::var("TESSEROXIDE_MEMPROF_BIG")
                .ok()
                .and_then(|v| v.parse::<f64>().ok())
            {
                imp::BIG.store((mb * 1048576.0) as usize, Relaxed);
            }
            std::env::var_os("TESSEROXIDE_MEMPROF").is_some()
        }) {
            return;
        }
        let live = imp::LIVE.load(Relaxed);
        let peak = imp::PEAK.swap(live, Relaxed);
        let mb = |b: usize| b as f64 / (1 << 20) as f64;
        eprintln!(
            "mem {_stage}: live {:.1} peak {:.1} total-peak {:.1}",
            mb(live),
            mb(peak),
            mb(imp::TOTAL_PEAK.load(Relaxed))
        );
    }
}
