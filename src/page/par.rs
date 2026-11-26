//! Parallelism helpers inside page layout. The thread budget is a thread-local value
//! ([`with_threads`]; page recognition sets it via `PageOptions::threads`), so the signatures of layout
//! functions do not change. All helpers are deterministic: results are merged in input order, each job
//! is computed independently of its input -> the result is independent of the thread count (with 1 thread
//! it runs directly in sequence).
//!
//! The helpers run on a **persistent worker pool** ([`run`]) instead of spawning threads per call (a
//! page makes hundreds of parallel calls; spawning and joining scoped threads cost ~4–5 % of the main
//! thread at 8 threads). The calling thread always takes part and, once its own share is done, runs
//! every share that no pool worker has picked up yet itself; it only ever waits for shares that are
//! running on another thread. Nested calls (a parallel helper inside a parallel job, a page recognized
//! by a batch worker) therefore cannot deadlock, and the pool never runs more threads than it has
//! workers: when it is busy, work simply stays on the caller. The pool grows on demand up to
//! [`pool_limit`] workers (logical CPUs − 1 by default, `TESSEROXIDE_POOL_MAX`).
use std::cell::Cell;
use std::collections::VecDeque;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

thread_local! {
    static THREADS: Cell<usize> = const { Cell::new(1) };
    /// nesting depth of `with_threads` (0 = no explicit budget on this thread)
    static SCOPED: Cell<usize> = const { Cell::new(0) };
}

/// Effective thread budget (at least 1).
pub fn threads() -> usize {
    THREADS.with(|t| t.get()).max(1)
}

/// The budget set by an enclosing [`with_threads`] on this thread, if any (`compat::adapter::page_threads`
/// uses it so that work started inside a batch worker, e.g. image decoding, stays within the worker's share).
pub fn scoped_threads() -> Option<usize> {
    (SCOPED.with(|s| s.get()) > 0).then(threads)
}

/// Runs `f` with a thread budget of `n` (the previous value is restored).
pub fn with_threads<R>(n: usize, f: impl FnOnce() -> R) -> R {
    let old = THREADS.with(|t| t.replace(n.max(1)));
    SCOPED.with(|s| s.set(s.get() + 1));
    struct Restore(usize);
    impl Drop for Restore {
        fn drop(&mut self) {
            THREADS.with(|t| t.set(self.0));
            SCOPED.with(|s| s.set(s.get() - 1));
        }
    }
    let _r = Restore(old);
    f()
}

// ------------------------------------------------------------------------------------------ pool

/// One parallel call: `n` shares of `func`, share 0 runs on the caller.
struct Job {
    /// `&(dyn Fn(usize) + Sync)` of the caller with its lifetime erased; only called while the caller
    /// is blocked in [`run`] (see the protocol there).
    func: *const (dyn Fn(usize) + Sync + 'static),
    n: usize,
    /// next share to hand out
    next: AtomicUsize,
    /// shares claimed by pool workers and not finished yet
    running: AtomicUsize,
    caller: std::thread::Thread,
    panic: Mutex<Option<Box<dyn std::any::Any + Send>>>,
}

// SAFETY: `func` points to a `Sync` closure; it is only dereferenced while the caller keeps it alive.
unsafe impl Send for Job {}
unsafe impl Sync for Job {}

impl Job {
    /// Runs share `k`, keeping the first panic.
    fn exec(&self, k: usize) {
        // SAFETY: see `run`: the closure outlives every call made through a claimed share.
        let f = unsafe { &*self.func };
        if let Err(p) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(k))) {
            let mut g = self.panic.lock().unwrap_or_else(|e| e.into_inner());
            if g.is_none() {
                *g = Some(p);
            }
        }
    }
}

struct Queue {
    jobs: VecDeque<Arc<Job>>,
    /// workers started / currently waiting for work
    total: usize,
    idle: usize,
}

struct Pool {
    q: Mutex<Queue>,
    cv: Condvar,
    limit: usize,
}

/// Maximum number of pool workers: `TESSEROXIDE_POOL_MAX`, else logical CPUs − 1 (the caller is the
/// remaining thread). Thread budgets above it still give correct results; the extra shares run on the
/// calling threads.
pub fn pool_limit() -> usize {
    pool().limit
}

fn pool() -> &'static Pool {
    static P: std::sync::OnceLock<Pool> = std::sync::OnceLock::new();
    P.get_or_init(|| {
        let cpus = std::thread::available_parallelism().map_or(1, |n| n.get());
        let limit = std::env::var("TESSEROXIDE_POOL_MAX")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .unwrap_or(cpus.saturating_sub(1))
            .min(1024);
        Pool {
            q: Mutex::new(Queue {
                jobs: VecDeque::new(),
                total: 0,
                idle: 0,
            }),
            cv: Condvar::new(),
            limit,
        }
    })
}

impl Pool {
    fn lock(&self) -> std::sync::MutexGuard<'_, Queue> {
        self.q.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Worker loop: claim shares of queued jobs (under the queue lock, so that a job is never claimed after
    /// its caller removed it), run them, report completion to the caller.
    fn worker(&'static self) {
        set_worker_qos();
        let mut g = self.lock();
        loop {
            let mut claimed = None;
            while let Some(job) = g.jobs.front() {
                let k = job.next.fetch_add(1, Ordering::AcqRel);
                if k >= job.n {
                    g.jobs.pop_front();
                    continue;
                }
                job.running.fetch_add(1, Ordering::AcqRel);
                let job = job.clone();
                if k + 1 >= job.n {
                    g.jobs.pop_front();
                }
                claimed = Some((job, k));
                break;
            }
            match claimed {
                Some((job, k)) => {
                    drop(g);
                    job.exec(k);
                    if job.running.fetch_sub(1, Ordering::AcqRel) == 1 {
                        job.caller.unpark();
                    }
                    g = self.lock();
                }
                None => {
                    g.idle += 1;
                    g = self.cv.wait(g).unwrap_or_else(|e| e.into_inner());
                    g.idle -= 1;
                }
            }
        }
    }
}

/// Runs `f(0)`, …, `f(n − 1)` in parallel on the calling thread and up to `n − 1` pool workers and
/// returns when all are done (a panic in any share is re-raised here). Which thread runs which share is
/// not specified: `f` must not depend on it (shares typically pull work items from a shared counter).
/// `f(0)` always runs on the calling thread; shares no worker has started by the time the caller is done
/// with its own run on the caller, so `run` never waits for a share that has not started.
pub fn run(n: usize, f: impl Fn(usize) + Sync) {
    if n <= 1 {
        if n == 1 {
            f(0);
        }
        return;
    }
    let p = pool();
    if p.limit == 0 {
        (0..n).for_each(f);
        return;
    }
    let fr: &(dyn Fn(usize) + Sync) = &f;
    // SAFETY (lifetime erasure): the pointer is only dereferenced in `Job::exec` for a share claimed
    // from the queue. Shares are claimed under the queue lock while the job is queued; below, the caller
    // removes the job under the same lock and then waits until `running` (claimed, unfinished shares)
    // is 0, also on unwinding (`Wait` guard). After that no thread can reach `f` any more.
    let func: *const (dyn Fn(usize) + Sync + 'static) =
        unsafe { std::mem::transmute(fr as *const (dyn Fn(usize) + Sync)) };
    let job = Arc::new(Job {
        func,
        n,
        next: AtomicUsize::new(1),
        running: AtomicUsize::new(0),
        caller: std::thread::current(),
        panic: Mutex::new(None),
    });
    {
        let mut g = p.lock();
        g.jobs.push_back(job.clone());
        let want = n - 1;
        // grow the pool if fewer workers are waiting than shares are offered
        let spawn = want.saturating_sub(g.idle).min(p.limit - g.total);
        for _ in 0..spawn {
            if std::thread::Builder::new()
                .name("tox-par".into())
                .spawn(|| pool().worker())
                .is_ok()
            {
                g.total += 1;
            }
        }
        if want >= g.idle {
            p.cv.notify_all();
        } else {
            for _ in 0..want {
                p.cv.notify_one();
            }
        }
    }
    struct Wait<'a>(&'a Pool, &'a Arc<Job>);
    impl Drop for Wait<'_> {
        fn drop(&mut self) {
            let (p, job) = (self.0, self.1);
            {
                let mut g = p.lock();
                if let Some(i) = g.jobs.iter().position(|j| Arc::ptr_eq(j, job)) {
                    g.jobs.remove(i);
                }
            }
            while job.running.load(Ordering::Acquire) != 0 {
                std::thread::park();
            }
        }
    }
    let wait = Wait(p, &job);
    job.exec(0);
    // the shares nobody has started yet
    loop {
        let k = job.next.fetch_add(1, Ordering::AcqRel);
        if k >= n {
            break;
        }
        job.exec(k);
    }
    drop(wait);
    if let Some(e) = job.panic.lock().unwrap_or_else(|e| e.into_inner()).take() {
        std::panic::resume_unwind(e);
    }
}

// ------------------------------------------------------------------------------------------ helpers

/// Runs two independent jobs in parallel (if budget > 1). The budget of the child jobs is split.
pub fn join<A: Send, B: Send>(
    fa: impl FnOnce() -> A + Send,
    fb: impl FnOnce() -> B + Send,
) -> (A, B) {
    let n = threads();
    if n <= 1 {
        return (fa(), fb());
    }
    let (na, nb) = (n - n / 2, n / 2);
    let fa = Mutex::new(Some(fa));
    let fb = Mutex::new(Some(fb));
    let (ra, rb) = (Mutex::new(None), Mutex::new(None));
    fn take<X>(m: &Mutex<Option<X>>) -> Option<X> {
        m.lock().unwrap_or_else(|e| e.into_inner()).take()
    }
    run(2, |k| {
        if k == 0 {
            if let Some(f) = take(&fa) {
                *ra.lock().unwrap_or_else(|e| e.into_inner()) = Some(with_threads(na, f));
            }
        } else if let Some(f) = take(&fb) {
            *rb.lock().unwrap_or_else(|e| e.into_inner()) = Some(with_threads(nb, f));
        }
    });
    (take(&ra).expect("job a ran"), take(&rb).expect("job b ran"))
}

/// Applies `f` to `items` in parallel; result order is input order. `min_per_thread`: minimum items
/// per thread (to avoid the cost of parallel startup for small jobs).
pub fn map<T: Sync, R: Send>(
    items: &[T],
    min_per_thread: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    let n = threads().min(items.len() / min_per_thread.max(1)).max(1);
    if n <= 1 {
        return items.iter().map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let parts: Vec<Mutex<Vec<(usize, R)>>> = (0..n).map(|_| Mutex::new(Vec::new())).collect();
    run(n, |k| {
        let mut v = Vec::new();
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= items.len() {
                break;
            }
            v.push((i, with_threads(1, || f(&items[i]))));
        }
        *parts[k].lock().unwrap_or_else(|e| e.into_inner()) = v;
    });
    let mut out: Vec<Option<R>> = (0..items.len()).map(|_| None).collect();
    for part in parts {
        for (i, r) in part.into_inner().unwrap_or_else(|e| e.into_inner()) {
            out[i] = Some(r);
        }
    }
    out.into_iter()
        .map(|r| r.expect("every item processed"))
        .collect()
}

/// Splits row-major output (rows of `row_len` elements) into consecutive row blocks and calls
/// `f(first_row, block)` in parallel. Each row block writes only its own output; if the total row count
/// is less than `min_rows * 2` or the budget is 1, a single call. The blocks (about 4 per thread, at
/// least `min_rows` rows each) are taken dynamically from a shared counter, so slower cores (E-cores on
/// hybrid CPUs, or cores shared with other processes) simply take fewer blocks.
pub fn rows_mut<T: Send>(
    out: &mut [T],
    row_len: usize,
    min_rows: usize,
    f: impl Fn(usize, &mut [T]) + Sync,
) {
    let rows = if row_len == 0 { 0 } else { out.len() / row_len };
    let min_rows = min_rows.max(1);
    let n = threads().min(rows / min_rows).max(1);
    if n <= 1 {
        f(0, out);
        return;
    }
    let blocks = (n * 4).min(rows / min_rows).max(n);
    let per = rows.div_ceil(blocks);
    let slots: Vec<Mutex<Option<(usize, &mut [T])>>> = out
        .chunks_mut(per * row_len)
        .enumerate()
        .map(|(k, ch)| Mutex::new(Some((k * per, ch))))
        .collect();
    let next = AtomicUsize::new(0);
    run(n, |_| {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            let Some(slot) = slots.get(i) else { break };
            let taken = slot.lock().unwrap_or_else(|e| e.into_inner()).take();
            if let Some((r0, ch)) = taken {
                with_threads(1, || f(r0, ch));
            }
        }
    });
}

/// Service class of the worker thread: shared policy [`crate::platform::worker_qos`]
/// (default macOS `QOS_CLASS_USER_INITIATED`; `TESSEROXIDE_QOS` / `TESSEROXIDE_NO_QOS`).
pub fn set_worker_qos() {
    crate::platform::worker_qos();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn order_and_budget() {
        let v: Vec<u32> = (0..1000).collect();
        for n in [1, 2, 3, 8, 10] {
            // Calling `threads()` from inside the worker thread must not panic.
            let r = with_threads(n, || {
                map(&v, 1, |&x| {
                    let _ = threads();
                    x * 3
                })
            });
            assert_eq!(r, v.iter().map(|&x| x * 3).collect::<Vec<_>>());
            let (a, b) = with_threads(n, || join(|| threads(), || threads()));
            assert!(a >= 1 && b >= 1 && (n == 1 || a + b == n));
        }
        assert_eq!(threads(), 1);
        assert_eq!(scoped_threads(), None);
        assert_eq!(with_threads(3, scoped_threads), Some(3));
        // rows_mut: every row written exactly once with its own index, for any budget
        for n in [1, 2, 3, 8, 32] {
            for rows in [0usize, 1, 7, 64, 1000] {
                let mut o = vec![0u32; rows * 3];
                with_threads(n, || {
                    rows_mut(&mut o, 3, 4, |r0, b| {
                        for (k, v) in b.iter_mut().enumerate() {
                            *v += (r0 * 3 + k) as u32 + 1;
                        }
                    })
                });
                assert!(
                    o.iter().enumerate().all(|(i, &v)| v == i as u32 + 1),
                    "n={n} rows={rows}"
                );
            }
        }
    }

    /// Nested parallel calls from many threads at once (more demand than pool workers): no deadlock,
    /// every share runs exactly once.
    #[test]
    fn nested_and_concurrent() {
        let total = AtomicUsize::new(0);
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| {
                    for _ in 0..50 {
                        let r = with_threads(8, || {
                            let (a, b) = join(
                                || {
                                    map(&(0..100u64).collect::<Vec<_>>(), 1, |&x| {
                                        with_threads(4, || {
                                            map(&[x, x + 1], 1, |&y| y).iter().sum::<u64>()
                                        })
                                    })
                                },
                                || {
                                    let mut o = vec![0u8; 4096];
                                    rows_mut(&mut o, 64, 1, |_, b| {
                                        b.iter_mut().for_each(|v| *v = 1)
                                    });
                                    o.iter().map(|&v| v as u64).sum::<u64>()
                                },
                            );
                            a.iter().sum::<u64>() + b
                        });
                        assert_eq!(r, (0..100u64).map(|x| 2 * x + 1).sum::<u64>() + 4096);
                        total.fetch_add(1, Ordering::Relaxed);
                    }
                });
            }
        });
        assert_eq!(total.load(Ordering::Relaxed), 300);
        assert!(pool().lock().total <= pool_limit());
    }

    #[test]
    fn panics_propagate() {
        for n in [2, 8] {
            let r = std::panic::catch_unwind(|| {
                with_threads(n, || {
                    map(&(0..64).collect::<Vec<i32>>(), 1, |&x| {
                        if x == 40 { panic!("boom") } else { x }
                    })
                })
            });
            assert!(r.is_err());
            let r = std::panic::catch_unwind(|| {
                with_threads(n, || join(|| 1, || -> i32 { panic!("b") }))
            });
            assert!(r.is_err());
        }
        // the pool still works afterwards
        assert_eq!(
            with_threads(4, || map(&[1, 2, 3, 4, 5, 6, 7, 8], 1, |&x| x + 1)),
            vec![2, 3, 4, 5, 6, 7, 8, 9]
        );
    }
}
