//! Small platform-specific helpers (do not affect output).
//!
//! macOS: thread QoS class (`pthread_set_qos_class_self_np`). On Apple silicon core selection
//! (P / E) is based on QoS: `background` is confined to E-cores, `utility` is biased toward them;
//! `default` and above prefer P-cores. Rust `std::thread` does NOT INHERIT the QoS of the thread that
//! spawns it (starts at `default`); therefore every thread must call this at its own start.
//!
//! Measurement (M2 Pro 6P+4E, corpus eng fast, 10 threads, idle machine): `default` ≈ `user-initiated`
//! ≈ `user-interactive` (~2100 lines/s), `utility` ~5% lower, `background` ~12x slower. Under load
//! `user-initiated` gained ~4% in page mode (6 threads).
//!
//! Single policy ([`worker_qos`]): all worker threads (page layout, batch line recognition, JPEG /
//! JPEG 2000 decoding) call it at their own start. If `TESSEROXIDE_QOS` is set, that class; if `TESSEROXIDE_NO_QOS` is set,
//! left untouched; otherwise `user-initiated`.

/// QoS class (`qos_class_t`)
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Qos {
    UserInteractive,
    UserInitiated,
    Default,
    Utility,
    Background,
}

impl Qos {
    /// `TESSEROXIDE_QOS` value: `user-interactive` | `user-initiated` | `default` | `utility` | `background`
    pub fn parse(s: &str) -> Option<Qos> {
        Some(
            match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
                "user-interactive" | "interactive" => Qos::UserInteractive,
                "user-initiated" | "initiated" => Qos::UserInitiated,
                "default" => Qos::Default,
                "utility" => Qos::Utility,
                "background" => Qos::Background,
                _ => return None,
            },
        )
    }
}

/// Sets the QoS class of the current thread (no effect outside macOS). `true` on success.
pub fn set_current_thread_qos(q: Qos) -> bool {
    #[cfg(target_os = "macos")]
    {
        // <sys/qos.h>
        let class: u32 = match q {
            Qos::UserInteractive => 0x21,
            Qos::UserInitiated => 0x19,
            Qos::Default => 0x15,
            Qos::Utility => 0x11,
            Qos::Background => 0x09,
        };
        unsafe extern "C" {
            fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
        }
        // SAFETY: libSystem function; it only changes the scheduling attribute of the calling thread.
        unsafe { pthread_set_qos_class_self_np(class, 0) == 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = q;
        false
    }
}

/// Worker thread policy (see the module doc); called at the start of every thread.
/// The class applied (None outside macOS or with `TESSEROXIDE_NO_QOS`).
pub fn worker_qos() -> Option<Qos> {
    pin_worker();
    set_qos_policy()
}

/// The QoS part of [`worker_qos`] (no placement).
fn set_qos_policy() -> Option<Qos> {
    use std::sync::OnceLock;
    static POLICY: OnceLock<Option<Qos>> = OnceLock::new();
    let q = (*POLICY.get_or_init(|| {
        if let Some(q) = std::env::var("TESSEROXIDE_QOS")
            .ok()
            .and_then(|v| Qos::parse(&v))
        {
            Some(q)
        } else if std::env::var_os("TESSEROXIDE_NO_QOS").is_some() {
            None
        } else {
            Some(Qos::UserInitiated)
        }
    }))?;
    set_current_thread_qos(q).then_some(q)
}

/// If the `TESSEROXIDE_QOS` environment variable is set, applies it to the current thread; the class applied.
pub fn apply_env_qos() -> Option<Qos> {
    let q = Qos::parse(&std::env::var("TESSEROXIDE_QOS").ok()?)?;
    set_current_thread_qos(q).then_some(q)
}

/// Logical CPU sets relevant for thread placement. On Linux read from sysfs: hybrid Intel CPUs (Alder
/// Lake and later) expose `/sys/devices/cpu_core/cpus` (P-cores) and `/sys/devices/cpu_atom/cpus`
/// (E-cores); SMT siblings come from `topology/thread_siblings_list`. Elsewhere (or on non-hybrid CPUs)
/// `perf` holds all online CPUs and `eff` is empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CpuTopology {
    /// performance cores' logical CPUs (all CPUs on a non-hybrid machine)
    pub perf: Vec<usize>,
    /// efficiency cores' logical CPUs (empty if not hybrid / unknown)
    pub eff: Vec<usize>,
    /// one logical CPU per physical performance core (the first SMT sibling)
    pub perf_phys: Vec<usize>,
}

impl CpuTopology {
    pub fn is_hybrid(&self) -> bool {
        !self.eff.is_empty() && !self.perf.is_empty()
    }
}

/// Parses a sysfs CPU list (`0-15,32,40-41`).
pub fn parse_cpu_list(s: &str) -> Vec<usize> {
    let mut v = Vec::new();
    for part in s.trim().split(',').filter(|p| !p.is_empty()) {
        match part.split_once('-') {
            Some((a, b)) => {
                if let (Ok(a), Ok(b)) = (a.trim().parse::<usize>(), b.trim().parse::<usize>()) {
                    v.extend(a..=b);
                }
            }
            None => v.extend(part.trim().parse::<usize>().ok()),
        }
    }
    v
}

/// The machine's [`CpuTopology`] (read once).
pub fn cpu_topology() -> &'static CpuTopology {
    use std::sync::OnceLock;
    static T: OnceLock<CpuTopology> = OnceLock::new();
    T.get_or_init(|| {
        let read = |p: &str| {
            std::fs::read_to_string(p)
                .ok()
                .map(|s| parse_cpu_list(&s))
                .unwrap_or_default()
        };
        let mut perf = read("/sys/devices/cpu_core/cpus");
        let eff = read("/sys/devices/cpu_atom/cpus");
        if perf.is_empty() {
            perf = read("/sys/devices/system/cpu/online");
        }
        if perf.is_empty() {
            perf = (0..std::thread::available_parallelism().map_or(1, |n| n.get())).collect();
        }
        let mut perf_phys = Vec::new();
        for &c in &perf {
            let sib = read(&format!(
                "/sys/devices/system/cpu/cpu{c}/topology/thread_siblings_list"
            ));
            if sib.first().is_none_or(|&f| f == c) {
                perf_phys.push(c);
            }
        }
        CpuTopology {
            perf,
            eff,
            perf_phys,
        }
    })
}

/// Restricts the calling thread to the given logical CPUs (Linux `sched_setaffinity`; no-op elsewhere).
/// `true` on success.
pub fn set_current_thread_cpus(cpus: &[usize]) -> bool {
    #[cfg(all(target_os = "linux", any(target_env = "gnu", target_env = "musl")))]
    {
        const WORDS: usize = 1024 / 64; // cpu_set_t: 1024 bits
        let mut set = [0u64; WORDS];
        for &c in cpus.iter().filter(|&&c| c < WORDS * 64) {
            set[c / 64] |= 1 << (c % 64);
        }
        if set.iter().all(|&w| w == 0) {
            return false;
        }
        unsafe extern "C" {
            fn sched_setaffinity(pid: i32, cpusetsize: usize, mask: *const u64) -> i32;
        }
        // SAFETY: plain libc call on the calling thread (pid 0) with a valid, fully sized mask.
        unsafe { sched_setaffinity(0, std::mem::size_of_val(&set), set.as_ptr()) == 0 }
    }
    #[cfg(not(all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))))]
    {
        let _ = cpus;
        false
    }
}

/// Pins the calling thread to one logical CPU (see [`set_current_thread_cpus`]).
pub fn pin_current_thread(cpu: usize) -> bool {
    set_current_thread_cpus(&[cpu])
}

/// The CPUs the process may run on (Linux `sched_getaffinity` of the first caller, read before any
/// placement here changes it; elsewhere: empty = unknown).
pub fn process_cpus() -> &'static [usize] {
    use std::sync::OnceLock;
    static C: OnceLock<Vec<usize>> = OnceLock::new();
    C.get_or_init(|| {
        #[cfg(all(target_os = "linux", any(target_env = "gnu", target_env = "musl")))]
        {
            const WORDS: usize = 1024 / 64;
            let mut set = [0u64; WORDS];
            unsafe extern "C" {
                fn sched_getaffinity(pid: i32, cpusetsize: usize, mask: *mut u64) -> i32;
            }
            // SAFETY: plain libc call on the calling thread with a valid, fully sized mask.
            if unsafe { sched_getaffinity(0, std::mem::size_of_val(&set), set.as_mut_ptr()) } == 0 {
                return (0..WORDS * 64)
                    .filter(|&c| set[c / 64] >> (c % 64) & 1 == 1)
                    .collect();
            }
            Vec::new()
        }
        #[cfg(not(all(target_os = "linux", any(target_env = "gnu", target_env = "musl"))))]
        Vec::new()
    })
}

/// Placement default when `TESSEROXIDE_PIN` is not set (see [`set_default_pin`]).
static DEFAULT_PIN: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Sets the placement mode used when `TESSEROXIDE_PIN` is not set (must be called before the first
/// page is recognized; later calls have no effect). The library default is no placement; the CLI sets
/// `pmask_main` (hybrid CPUs only, see [`apply_caller_placement`]).
pub fn set_default_pin(mode: &'static str) {
    let _ = DEFAULT_PIN.set(mode);
}

/// Placement mode: (restrict to a mask instead of one CPU each, the CPU list, also the caller of page
/// recognition, set explicitly by `TESSEROXIDE_PIN`).
fn pin_mode() -> &'static (bool, Vec<usize>, bool, bool) {
    use std::sync::OnceLock;
    static MODE: OnceLock<(bool, Vec<usize>, bool, bool)> = OnceLock::new();
    MODE.get_or_init(|| {
        let _ = process_cpus(); // the unrestricted mask, before anything is restricted
        let t = cpu_topology();
        let env = std::env::var("TESSEROXIDE_PIN").ok();
        let explicit = env.is_some();
        let mode = env.unwrap_or_else(|| DEFAULT_PIN.get().copied().unwrap_or("none").to_string());
        let (m, l, c) = match mode.trim() {
            "pmask" if t.is_hybrid() => (true, t.perf.clone(), false),
            "pmask_main" if t.is_hybrid() => (true, t.perf.clone(), true),
            "perf" => (false, t.perf.clone(), false),
            "perf_phys" => (false, t.perf_phys.clone(), false),
            "all" => (false, t.perf.iter().chain(&t.eff).copied().collect(), false),
            _ => (false, Vec::new(), false),
        };
        (m, l, c, explicit)
    })
}

/// Worker placement for in-page workers (`page::par` pool, line batches, decoders). `TESSEROXIDE_PIN=`
/// - `pmask`: every worker may run on any P-core logical CPU (hybrid CPUs; the OS still balances)
/// - `pmask_main`: `pmask`, and the thread that starts page recognition too ([`apply_caller_placement`])
/// - `perf` / `perf_phys` / `all`: each worker pinned to one CPU, round-robin in start order over the
///   P-core logical CPUs / one per physical P-core / P then E.
/// - `none`: no placement.
///
/// Library default `none`; the CLI defaults to `pmask_main`, which only acts on hybrid CPUs (Linux
/// sysfs `cpu_core` / `cpu_atom`): i9-14900K, PSM 3, 8 threads, 38 pages: −8 % time, because the
/// serial parts of page layout no longer land on an E-core.
fn pin_worker() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let (mask, list, _, _) = pin_mode();
    if list.is_empty() {
        return;
    }
    if *mask {
        set_current_thread_cpus(list);
    } else {
        let i = NEXT.fetch_add(1, Ordering::Relaxed);
        pin_current_thread(list[i % list.len()]);
    }
}

/// `pmask_main` (explicit, or the CLI default on hybrid CPUs): restricts the calling thread (the one
/// running the serial parts of page layout) to the P-cores. No-op in every other mode.
pub fn apply_caller_placement() {
    let (_, list, main, _) = pin_mode();
    if *main && set_current_thread_cpus(list) {
        CALLER_RESTRICTED.store(true, std::sync::atomic::Ordering::Relaxed);
    }
}

/// [`apply_caller_placement`] restricted a thread (whose children inherit the mask on Linux).
static CALLER_RESTRICTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// NUMA nodes with the CPUs of each that this process may use (Linux sysfs; nodes without such CPUs are
/// left out). One entry (or none) on single-node machines and elsewhere.
pub fn numa_nodes() -> &'static [Vec<usize>] {
    use std::sync::OnceLock;
    static N: OnceLock<Vec<Vec<usize>>> = OnceLock::new();
    N.get_or_init(|| {
        let allowed = process_cpus();
        let mut nodes = Vec::new();
        for k in 0..1024 {
            let Ok(s) =
                std::fs::read_to_string(format!("/sys/devices/system/node/node{k}/cpulist"))
            else {
                if k > 0
                    && std::fs::metadata(format!("/sys/devices/system/node/node{}", k + 1)).is_err()
                {
                    break;
                }
                continue;
            };
            let cpus: Vec<usize> = parse_cpu_list(&s)
                .into_iter()
                .filter(|c| allowed.is_empty() || allowed.contains(c))
                .collect();
            if !cpus.is_empty() {
                nodes.push(cpus);
            }
        }
        nodes
    })
}

/// `TESSEROXIDE_NUMA=1` (or `on` / `auto`): place page-batch workers per NUMA node when the process may
/// use CPUs of more than one node. Unset / anything else: off (the default; not measured to pay off yet,
/// see README "Server deployment").
fn numa_placement() -> bool {
    use std::sync::OnceLock;
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(
        || match std::env::var("TESSEROXIDE_NUMA").as_deref().map(str::trim) {
            Ok("1") | Ok("on") | Ok("auto") => numa_nodes().len() > 1,
            _ => false,
        },
    )
}

/// Start of page-batch worker `index` of `workers` (`batch::ordered_each`): QoS class, and placement.
/// Batch workers use all CPUs of the process (E-cores add throughput when every core runs its own page),
/// so a caller restricted by the CLI's default `pmask_main` does not leak its P-core mask into them
/// (Linux threads inherit the creator's affinity); an explicit `TESSEROXIDE_PIN` keeps applying as for
/// other workers. With `numa_placement`, worker `index` is restricted to node `index * nodes / workers`:
/// its page buffers are then first touched, hence allocated, on its own node.
pub fn batch_worker_start(index: usize, workers: usize) {
    let (_, _, _, explicit) = pin_mode();
    if *explicit {
        worker_qos();
        return;
    }
    set_qos_policy();
    let nodes = numa_nodes();
    if numa_placement() && workers > 0 {
        set_current_thread_cpus(&nodes[index * nodes.len() / workers]);
    } else if CALLER_RESTRICTED.load(std::sync::atomic::Ordering::Relaxed)
        && !process_cpus().is_empty()
    {
        set_current_thread_cpus(process_cpus());
    }
}

// ------------------------------------------------------------------------------ transparent huge pages

/// Transparent-huge-page policy of the process (Linux; no effect elsewhere). `TESSEROXIDE_THP=`
/// - `on`: leave THP as the system configures it (page buffers ≥ 16 MB are advised `MADV_HUGEPAGE` by
///   `io`, so their first touch faults in 2 MB pages);
/// - `off`: disable THP for the whole process (`prctl(PR_SET_THP_DISABLE)`);
/// - `batch`: disable it while a page batch with several workers runs ([`batch_thp_scope`]).
///
/// Why: with the common `defrag=madvise` setting a fault in an advised region does **synchronous direct
/// compaction** when no free 2 MB block is at hand. On a long-running server with fragmented memory that
/// almost always fails (observed: 4.8 M compaction stalls, 99 % failed) after migrating pages, while
/// holding the address-space lock; in a process with several worker threads every migrated or unmapped
/// page also needs TLB-shootdown IPIs to all their CPUs (ms each in a VM). Measured on an x86-64 server
/// in that state (38 pages, PSM 3, 14 interleaved runs, medians; pages/min): `--jobs 8` 788 → 1386
/// (sys time 3.8 → 0.9 s, ~500 → 0 compaction stalls per run; 8 separate processes: 1280), 1 process ×
/// 8 threads 532 → 718, 1 thread 239 → 272. With unfragmented memory `--jobs 8` was the same with and
/// without THP (1431 / 1427); THP then only saves the 4 KB faults of the few buffers ≥ 16 MB (~1 % of a
/// page by estimate).
///
/// Library default `batch` (the process-wide flag is only changed while a multi-worker batch runs, then
/// restored); the CLI default is `off`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Thp {
    On,
    Off,
    Batch,
}

static DEFAULT_THP: std::sync::OnceLock<Thp> = std::sync::OnceLock::new();

/// Sets the policy used when `TESSEROXIDE_THP` is not set (before [`thp_policy`] is first read).
pub fn set_default_thp(t: Thp) {
    let _ = DEFAULT_THP.set(t);
}

/// The effective policy (`TESSEROXIDE_THP`, else the default, see [`Thp`]).
pub fn thp_policy() -> Thp {
    static P: std::sync::OnceLock<Thp> = std::sync::OnceLock::new();
    *P.get_or_init(
        || match std::env::var("TESSEROXIDE_THP").as_deref().map(str::trim) {
            Ok("on") => Thp::On,
            Ok("off") => Thp::Off,
            Ok("batch") => Thp::Batch,
            _ => DEFAULT_THP.get().copied().unwrap_or(Thp::Batch),
        },
    )
}

/// Enables / disables transparent huge pages for the whole process (Linux `PR_SET_THP_DISABLE`; affects
/// new faults, threads included). `true` on success.
pub fn set_process_thp(enabled: bool) -> bool {
    #[cfg(target_os = "linux")]
    {
        const PR_SET_THP_DISABLE: i32 = 41;
        unsafe extern "C" {
            fn prctl(option: i32, ...) -> i32;
        }
        // SAFETY: prctl with integer arguments; only changes the process's THP flag.
        unsafe {
            prctl(
                PR_SET_THP_DISABLE,
                (!enabled) as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
            ) == 0
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = enabled;
        false
    }
}

/// Whether THP is currently disabled for the process (`PR_GET_THP_DISABLE`; `false` elsewhere).
pub fn process_thp_disabled() -> bool {
    #[cfg(target_os = "linux")]
    {
        const PR_GET_THP_DISABLE: i32 = 42;
        unsafe extern "C" {
            fn prctl(option: i32, ...) -> i32;
        }
        // SAFETY: read-only prctl query
        unsafe {
            prctl(
                PR_GET_THP_DISABLE,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
                0 as std::ffi::c_ulong,
            ) == 1
        }
    }
    #[cfg(not(target_os = "linux"))]
    false
}

/// Applies [`Thp::Off`] at program start (the CLI calls it after setting its default).
pub fn apply_thp_policy() {
    if thp_policy() == Thp::Off {
        set_process_thp(false);
    }
}

/// (running batches, THP was disabled by the first of them)
static THP_BATCHES: std::sync::Mutex<(usize, bool)> = std::sync::Mutex::new((0, false));

/// With [`Thp::Batch`], disables THP while page batches with `workers >= 2` run (re-enabled when the last
/// one ends). See [`Thp`].
pub fn batch_thp_scope(workers: usize) -> ThpScope {
    let on = workers >= 2 && thp_policy() == Thp::Batch;
    if on {
        let mut g = THP_BATCHES.lock().unwrap_or_else(|e| e.into_inner());
        if g.0 == 0 {
            // leave a disable inherited from the parent (or set by the host program) alone
            g.1 = !process_thp_disabled() && set_process_thp(false);
        }
        g.0 += 1;
    }
    ThpScope(on)
}

/// See [`batch_thp_scope`].
pub struct ThpScope(bool);

impl Drop for ThpScope {
    fn drop(&mut self) {
        if self.0 {
            let mut g = THP_BATCHES.lock().unwrap_or_else(|e| e.into_inner());
            g.0 -= 1;
            if g.0 == 0 && g.1 {
                set_process_thp(true);
                g.1 = false;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thp_switch() {
        // the library default leaves THP alone; the switch itself works on Linux
        assert_eq!(set_process_thp(false), cfg!(target_os = "linux"));
        assert_eq!(process_thp_disabled(), cfg!(target_os = "linux"));
        assert_eq!(set_process_thp(true), cfg!(target_os = "linux"));
        assert!(!process_thp_disabled());
        let _g = batch_thp_scope(4);
    }

    #[test]
    fn cpu_lists() {
        assert_eq!(parse_cpu_list("0-3,8,10-11\n"), vec![0, 1, 2, 3, 8, 10, 11]);
        assert_eq!(parse_cpu_list(""), Vec::<usize>::new());
        let t = cpu_topology();
        assert!(!t.perf.is_empty() && !t.perf_phys.is_empty() && t.perf_phys.len() <= t.perf.len());
        assert!(t.perf_phys.iter().all(|c| t.perf.contains(c)));
    }

    #[test]
    fn qos_parsing() {
        assert_eq!(Qos::parse("user_initiated"), Some(Qos::UserInitiated));
        assert_eq!(Qos::parse(" Utility "), Some(Qos::Utility));
        assert_eq!(Qos::parse("x"), None);
        // on macOS it can be applied to the current thread and spawned threads inherit it
        assert_eq!(
            set_current_thread_qos(Qos::UserInitiated),
            cfg!(target_os = "macos")
        );
        #[cfg(target_os = "macos")]
        {
            unsafe extern "C" {
                fn qos_class_self() -> u32;
            }
            // SAFETY: side-effect-free libSystem query
            let main = unsafe { qos_class_self() };
            assert_eq!(main, 0x19);
            // a spawned thread does not inherit (default = 0x15), it sets its own
            let child = std::thread::spawn(|| {
                let before = unsafe { qos_class_self() };
                set_current_thread_qos(Qos::Utility);
                (before, unsafe { qos_class_self() })
            })
            .join()
            .unwrap();
            assert_eq!(child, (0x15, 0x11));
        }
    }
}
