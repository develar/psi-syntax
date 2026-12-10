//! The operating system as a measurement sees it: a child process timed by its own resource usage, the load average,
//! the processes busy right now. Every OS difference of a timed run and of the host's state is here; the machine a
//! result describes and the commands a run starts are the caller's.
use anyhow::{Context, Result, bail};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// One finished child: wall time from spawn to exit, CPU time (user + system, its waited-for children included) and
/// peak resident memory from the kernel's record of that one process, and the instructions retired and cycles of its
/// run where the hardware counters are readable (`counters`: what they cover differs by platform), `None` elsewhere.
/// `foreign_cpu` is the CPU time the rest of the host took meanwhile (`host_busy` over the run less the child's
/// CPU), to `HOST_TICK` of each core: what a neighbour's burst cost the run's wall.
#[derive(Debug, Clone, Default)]
pub struct Run {
    pub wall: Duration,
    pub cpu: Option<Duration>,
    /// `wait4`'s `ru_maxrss`. On Linux it is never under the resident size of the process that forked the child (the
    /// kernel folds the memory the child had before its exec into it): from a parent that holds more than the child
    /// will, read `peak_footprint`.
    pub max_rss_bytes: Option<u64>,
    /// The peak of the child's memory (`Memory::peak_footprint`: macOS's physical footprint, Linux's resident
    /// high-water mark), sampled while `run_within` waits for it. `None` where the platform has no `memory` or the child
    /// ended before a sample.
    pub peak_footprint: Option<u64>,
    pub instructions: Option<u64>,
    pub cycles: Option<u64>,
    pub foreign_cpu: Option<Duration>,
    pub code: i32,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl Run {
    pub fn wall_ms(&self) -> f64 {
        self.wall.as_secs_f64() * 1000.0
    }
    pub fn cpu_ms(&self) -> f64 {
        self.cpu.map_or(0.0, |c| c.as_secs_f64() * 1000.0)
    }
    pub fn foreign_cpu_ms(&self) -> Option<f64> {
        self.foreign_cpu.map(|c| c.as_secs_f64() * 1000.0)
    }
    /// stdout then stderr, as text: what the output parsers read.
    pub fn text(&self) -> String {
        let mut s = String::from_utf8_lossy(&self.stdout).into_owned();
        s.push_str(&String::from_utf8_lossy(&self.stderr));
        s
    }
}

/// Run `cmd` to its end with captured output and time it. A non-zero exit is an error carrying the output: a fast
/// failure is not a fast answer.
pub fn run_timed(cmd: &mut Command) -> Result<Run> {
    let run = run_measured(cmd)?;
    if run.code != 0 {
        bail!("{cmd:?} exited {}:\n{}", run.code, run.text());
    }
    Ok(run)
}

/// `run_timed` without the exit check. A child whose process tree stops working is killed (`watch`): a deadlocked
/// query fails the run with its stacks instead of holding it for hours.
pub fn run_measured(cmd: &mut Command) -> Result<Run> {
    run_watched(cmd, watch::window())
}

fn run_watched(cmd: &mut Command, window: Option<Duration>) -> Result<Run> {
    let counting = counters::Counting::arm(cmd);
    let busy = host_busy();
    let mut p = Piped::spawn(cmd)?;
    let counters = counting.started();
    let watch = window.map(|w| watch::Watch::start(p.child.id(), w));
    // The child stays unreaped until the watch has stopped: a zombie of ours keeps its pid, so a kill the watch sends
    // while it samples never reaches another process that took the pid (#2155). `wait_with_usage` reaps it after.
    #[cfg(unix)]
    let exited = exited_unreaped(p.child.id() as libc::pid_t, ExitWait::Block);
    let stalled = watch.and_then(watch::Watch::stop);
    let waited = wait_with_usage(&mut p.child, counters);
    #[cfg(unix)]
    exited.context("waitid")?;
    let (code, cpu, max_rss_bytes, counted) = waited?;
    if let Some(stall) = stalled {
        let run = p.finish(code);
        return Err(Stalled {
            what: format!("{cmd:?}"),
            stall,
            stderr: String::from_utf8_lossy(&run.stderr).into_owned(),
        }
        .into());
    }
    let foreign_cpu =
        busy.zip(host_busy()).zip(cpu).map(|((before, after), cpu)| after.since(before).saturating_sub(cpu));
    let (instructions, cycles) = counted.map_or((None, None), |(i, c)| (Some(i), Some(c)));
    Ok(Run { cpu, max_rss_bytes, instructions, cycles, foreign_cpu, ..p.finish(code) })
}

/// A child `run_measured` killed because its process tree did no work for a whole window: a deadlock, a wait on
/// something that never comes. Its stacks, sampled before the kill, are at `stall.stacks` where the platform has a
/// sampler.
#[derive(Debug)]
pub struct Stalled {
    pub what: String,
    pub stall: Stall,
    pub stderr: String,
}

/// What a stalled tree looked like.
#[derive(Debug, Clone)]
pub struct Stall {
    pub window: Duration,
    pub processes: usize,
    pub stacks: Option<std::path::PathBuf>,
}

impl std::fmt::Display for Stalled {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let tail: Vec<&str> = self.stderr.lines().rev().take(20).collect::<Vec<_>>().into_iter().rev().collect();
        write!(
            f,
            "{} did no work for {} s ({} process(es), {}) and was killed{}; its stderr ended:\n{}",
            self.what,
            self.stall.window.as_secs(),
            self.stall.processes,
            watch::WORK,
            self.stall.stacks.as_ref().map_or(String::new(), |p| format!("; its stacks: {}", p.display())),
            tail.join("\n")
        )
    }
}

impl std::error::Error for Stalled {}

/// The watchdog of a measured child: its process tree's work, read every `TICK`. Work is what the kernel counts for
/// each process of the tree (the child and its descendants: `cargo` waits on `rustc`, `npx` on node): instructions
/// retired on macOS, CPU ticks on Linux. A window in which no process of the tree does `FLOOR` of it and none starts
/// is a stall: the root's stacks are sampled (macOS `sample`), then the tree is killed, and the child's wait returns.
/// The window runs on the time the tree was blocked, not on the wall (`Clock`): a tree that waits for a CPU of a host
/// loaded past its cores is starved, not stalled. `AB_STALL_S` sets the window (default 600 s; `0` turns the watch
/// off); a measured query of an A/B takes seconds, an index build minutes, each of them working all along.
#[cfg(unix)]
pub mod watch {
    use super::Stall;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::sync::mpsc;
    use std::time::{Duration, Instant};

    const DEFAULT: Duration = Duration::from_secs(600);
    const TICK: Duration = Duration::from_secs(5);
    /// What the tree must do within a window: about 0.3 s of CPU.
    #[cfg(target_os = "macos")]
    pub(super) const FLOOR: u64 = 1_000_000_000;
    #[cfg(target_os = "macos")]
    pub const WORK: &str = "under 1e9 instructions";
    #[cfg(not(target_os = "macos"))]
    pub(super) const FLOOR: u64 = 30;
    #[cfg(not(target_os = "macos"))]
    pub const WORK: &str = "under 0.3 s of CPU";

    /// The window `run_measured` watches with: `AB_STALL_S`, else `DEFAULT`; None when `0` or on a platform that
    /// cannot read a process's work.
    pub fn window() -> Option<Duration> {
        let w = match std::env::var("AB_STALL_S").ok().and_then(|v| v.trim().parse::<u64>().ok()) {
            Some(0) => return None,
            Some(s) => Duration::from_secs(s),
            None => DEFAULT,
        };
        cfg!(any(target_os = "macos", target_os = "linux")).then_some(w)
    }

    pub struct Watch {
        stop: mpsc::Sender<()>,
        thread: std::thread::JoinHandle<Option<Stall>>,
    }

    impl Watch {
        pub fn start(pid: u32, window: Duration) -> Watch {
            let (stop, stopped) = mpsc::channel();
            let tick = TICK.min(window / 4).max(Duration::from_millis(50));
            let thread = std::thread::spawn(move || watch(pid as libc::pid_t, window, tick, &stopped));
            Watch { stop, thread }
        }

        /// Ends the watch after the child's wait: the stall it killed the child for, if it did.
        pub fn stop(self) -> Option<Stall> {
            let _ = self.stop.send(());
            self.thread.join().ok().flatten()
        }
    }

    /// What a process has done so far: its work (`WORK`'s unit) and the time it was runnable, running or waiting for
    /// a CPU.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) struct Reading {
        pub(super) work: u64,
        pub(super) runnable: Duration,
    }

    /// The stall clock of a tree, fed a reading of each of its processes every tick: a stall is `window` of time in
    /// which no process of the tree was runnable, and the tree did less than `FLOOR` of work and started no process.
    /// A tick adds its wall less the time the tree's processes were runnable in it, so a tree that sleeps on a pipe,
    /// a lock or a signal runs the window down at the wall's pace, and one that a loaded host leaves without a CPU
    /// (a second without one on a Mac at load 67, #818) does not run it down at all: the window is a span of blocked
    /// time, which no neighbour's load stretches or shrinks.
    pub(super) struct Clock {
        window: Duration,
        blocked: Duration,
        done: u64,
        seen: HashMap<libc::pid_t, Reading>,
    }

    impl Clock {
        pub(super) fn new(window: Duration) -> Clock {
            Clock { window, blocked: Duration::ZERO, done: 0, seen: HashMap::new() }
        }

        /// One tick of `wall` since the last, with the readings of the tree's processes (`root` first): whether the
        /// tree has stalled. The root, spawned as the watch started, did all it did so far within the first tick.
        pub(super) fn tick(
            &mut self,
            wall: Duration,
            root: libc::pid_t,
            readings: impl IntoIterator<Item = (libc::pid_t, Reading)>,
        ) -> bool {
            let mut runnable = Duration::ZERO;
            for (pid, now) in readings {
                let before = match self.seen.insert(pid, now) {
                    Some(before) => before,
                    // A process the tree started: it works.
                    None if pid != root => {
                        self.done += FLOOR;
                        continue;
                    }
                    None => Reading { work: 0, runnable: Duration::ZERO },
                };
                self.done += now.work.saturating_sub(before.work);
                runnable += now.runnable.saturating_sub(before.runnable);
            }
            if self.done >= FLOOR {
                (self.blocked, self.done) = (Duration::ZERO, 0);
                return false;
            }
            self.blocked += wall.saturating_sub(runnable);
            self.blocked >= self.window
        }
    }

    fn watch(root: libc::pid_t, window: Duration, tick: Duration, stopped: &mpsc::Receiver<()>) -> Option<Stall> {
        let mut clock = Clock::new(window);
        let mut last = Instant::now();
        loop {
            if stopped.recv_timeout(tick).is_ok() || !running(root) {
                return None;
            }
            let tree = tree(root);
            let wall = last.elapsed();
            last = Instant::now();
            if clock.tick(wall, root, tree.iter().filter_map(|&(pid, _)| Some((pid, reading(pid)?)))) {
                if !running(root) {
                    return None;
                }
                let stacks = sample(root);
                kill_listed(&tree);
                return Some(Stall { window, processes: tree.len(), stacks });
            }
        }
    }

    /// Is `pid`, our unreaped child, still running (not exited, not reaped): a stopped watch never signals a reused pid.
    fn running(pid: libc::pid_t) -> bool {
        !super::exited_unreaped(pid, super::ExitWait::Poll).unwrap_or(true)
    }

    /// SIGKILL to each process of `tree` (`tree`: listed with its start), children first, while it is still the
    /// process listed. A descendant listed before the seconds of `sample` may have exited since and left its pid to
    /// another process of the user; the root stays a zombie of ours until the watch stops (`run_watched`), and is
    /// checked the same way all the same (#2155).
    pub(super) fn kill_listed(tree: &[(libc::pid_t, Option<u64>)]) {
        for &(pid, started) in tree.iter().rev() {
            if started.is_some_and(|s| start(pid) == Some(s)) {
                // SAFETY: SIGKILL to a process whose start is the one listed with its pid.
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }

    /// `root` and its descendants, parents first, each with its start (`start`) as it was listed: the identity a
    /// signal checks again, since a pid that exits is free for reuse.
    pub(super) fn tree(root: libc::pid_t) -> Vec<(libc::pid_t, Option<u64>)> {
        let mut out = vec![(root, start(root))];
        let mut i = 0;
        while i < out.len() && out.len() < 4096 {
            let kids = children(out[i].0);
            out.extend(kids.into_iter().filter(|k| *k > 0).map(|k| (k, start(k))));
            i += 1;
        }
        out
    }

    /// When `pid` started (Mach's absolute time on macOS, `ri_proc_start_abstime`; clock ticks since boot on Linux):
    /// with the pid, the identity of a process, the rule of `accio_platform::process_image` (this crate links no accio
    /// crate). None for a process gone or not inspectable.
    #[cfg(target_os = "macos")]
    pub(super) fn start(pid: libc::pid_t) -> Option<u64> {
        rusage(pid).map(|ri| ri.ri_proc_start_abstime)
    }

    /// Field 22 of `/proc/<pid>/stat`, after the command's closing parenthesis.
    #[cfg(target_os = "linux")]
    pub(super) fn start(pid: libc::pid_t) -> Option<u64> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        stat.rsplit_once(')')?.1.split_whitespace().nth(22 - 3)?.parse().ok()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    pub(super) fn start(_: libc::pid_t) -> Option<u64> {
        None
    }

    #[cfg(target_os = "macos")]
    fn children(pid: libc::pid_t) -> Vec<libc::pid_t> {
        let mut buf = vec![0 as libc::pid_t; 1024];
        let bytes = (buf.len() * std::mem::size_of::<libc::pid_t>()) as libc::c_int;
        // SAFETY: room for `bytes`; the call writes at most that many and returns how many pids it wrote.
        let n = unsafe { libc::proc_listchildpids(pid, buf.as_mut_ptr().cast(), bytes) };
        buf.truncate(n.max(0) as usize);
        buf
    }

    #[cfg(target_os = "linux")]
    fn children(pid: libc::pid_t) -> Vec<libc::pid_t> {
        let Ok(tasks) = std::fs::read_dir(format!("/proc/{pid}/task")) else { return Vec::new() };
        tasks
            .flatten()
            .filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok())
            .flat_map(|c| c.split_whitespace().filter_map(|p| p.parse().ok()).collect::<Vec<_>>())
            .collect()
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn children(_: libc::pid_t) -> Vec<libc::pid_t> {
        Vec::new()
    }

    /// What `pid` has done so far: instructions retired and the time runnable (`ri_runnable_time`, running or
    /// waiting for a CPU), both of the whole process, the times in Mach's ticks (`mach_timebase_info`).
    #[cfg(target_os = "macos")]
    #[allow(deprecated)] // libc points Mach's calls to the mach2 crate; the tools take no dependency for one of them
    fn reading(pid: libc::pid_t) -> Option<Reading> {
        static TIMEBASE: std::sync::OnceLock<(u64, u64)> = std::sync::OnceLock::new();
        let &(numer, denom) = TIMEBASE.get_or_init(|| {
            let mut tb = libc::mach_timebase_info { numer: 0, denom: 0 };
            // SAFETY: an out-pointer to a timebase the call fills.
            let ok = unsafe { libc::mach_timebase_info(&mut tb) } == libc::KERN_SUCCESS && tb.denom != 0;
            if ok { (u64::from(tb.numer), u64::from(tb.denom)) } else { (1, 1) }
        });
        let ri = rusage(pid)?;
        let ns = u128::from(ri.ri_runnable_time) * u128::from(numer) / u128::from(denom);
        Some(Reading { work: ri.ri_instructions, runnable: Duration::from_nanos(u64::try_from(ns).unwrap_or(u64::MAX)) })
    }

    /// The resource usage of `pid` as `proc_pid_rusage` gives it (`RUSAGE_INFO_V4`), None for a process gone.
    #[cfg(target_os = "macos")]
    fn rusage(pid: libc::pid_t) -> Option<libc::rusage_info_v4> {
        // SAFETY: a zeroed rusage_info_v4 is valid; proc_pid_rusage writes one of its flavor into it.
        let mut ri: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let r =
            unsafe { libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&mut ri as *mut libc::rusage_info_v4).cast()) };
        (r == 0).then_some(ri)
    }

    /// utime + stime of `/proc/<pid>/stat`, in clock ticks, and the time runnable: the CPU and run-queue times of
    /// `/proc/<pid>/task/*/schedstat` (nanoseconds), none where the kernel keeps no schedstat.
    #[cfg(target_os = "linux")]
    fn reading(pid: libc::pid_t) -> Option<Reading> {
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
        let fields: Vec<&str> = stat.rsplit_once(')')?.1.split_whitespace().collect();
        let work = fields.get(11)?.parse::<u64>().ok()? + fields.get(12)?.parse::<u64>().ok()?;
        let runnable = std::fs::read_dir(format!("/proc/{pid}/task"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|t| std::fs::read_to_string(t.path().join("schedstat")).ok())
            .filter_map(|s| {
                let mut f = s.split_whitespace().map(|x| x.parse::<u64>().ok());
                Some(f.next()?? + f.next()??)
            })
            .sum();
        Some(Reading { work, runnable: Duration::from_nanos(runnable) })
    }

    #[cfg(not(any(target_os = "macos", target_os = "linux")))]
    fn reading(_: libc::pid_t) -> Option<Reading> {
        None
    }

    /// The stacks of `pid` for a few seconds, in a file of the temporary directory (macOS `sample`).
    pub(super) fn sample(pid: libc::pid_t) -> Option<PathBuf> {
        if !cfg!(target_os = "macos") {
            return None;
        }
        let path = std::env::temp_dir().join(format!("ab-stacks-{pid}-{}.txt", std::process::id()));
        let mut sampler = std::process::Command::new("/usr/bin/sample")
            .arg(pid.to_string())
            .arg("3")
            .arg("-file")
            .arg(&path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .ok()?;
        // A sampler that hangs (symbols of a huge binary, a stuck task port) or a Ctrl+C gives up the stacks, never
        // the timeout or the kill they come before.
        let t = Instant::now();
        let ok = loop {
            match sampler.try_wait() {
                Ok(Some(status)) => break status.success(),
                Ok(None) if t.elapsed() < SAMPLE_DEADLINE && !super::INTERRUPTED.load(super::Ordering::SeqCst) => {
                    std::thread::sleep(Duration::from_millis(20));
                }
                _ => {
                    let _ = sampler.kill();
                    let _ = sampler.wait();
                    break false;
                }
            }
        };
        (ok && path.is_file()).then_some(path)
    }

    /// How long `sample` waits for the sampler: its 3 s and the symbols of the report.
    const SAMPLE_DEADLINE: Duration = Duration::from_secs(30);
}

#[cfg(not(unix))]
pub mod watch {
    use std::time::Duration;

    pub const WORK: &str = "no work";

    pub fn window() -> Option<Duration> {
        None
    }

    pub struct Watch;

    impl Watch {
        pub fn start(_: u32, _: Duration) -> Watch {
            Watch
        }

        pub fn stop(self) -> Option<super::Stall> {
            None
        }
    }
}

/// The clock of the host's CPU accounting: each core's busy time counts in ticks of 10 ms (`CLK_TCK`, Mach's
/// `cpu_ticks`), so a difference of two readings is off by up to a tick per core.
pub const HOST_TICK: Duration = Duration::from_millis(10);

/// The busy time of every core of the host since boot (user, nice and system), in `HOST_TICK`s: the sum over the
/// processors of `host_processor_info`'s `PROCESSOR_CPU_LOAD_INFO` on macOS (not `host_statistics`'
/// `HOST_CPU_LOAD_INFO`, which XNU rate-limits: it repeats a cached reading for about 0.75 s, then jumps), the `cpu`
/// line of `/proc/stat` on Linux (user, nice, system, irq, softirq, steal; not idle or iowait); `None` elsewhere.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Busy(u64);

impl Busy {
    /// The busy time of the host between `earlier` and this reading (none across a core's 32-bit wrap on macOS, after
    /// some 16 months of uptime).
    pub fn since(self, earlier: Busy) -> Duration {
        HOST_TICK.saturating_mul(u32::try_from(self.0.saturating_sub(earlier.0)).unwrap_or(u32::MAX))
    }
}

#[cfg(target_os = "macos")]
#[allow(deprecated)] // libc points Mach's calls to the mach2 crate; the tools take no dependency for two of them
pub fn host_busy() -> Option<Busy> {
    // One send right of the host port for the process: each `mach_host_self` adds a reference to it.
    static HOST: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
    // SAFETY: mach_host_self has no preconditions.
    let host = *HOST.get_or_init(|| unsafe { libc::mach_host_self() });
    let (mut cpus, mut info, mut count): (libc::natural_t, libc::processor_info_array_t, libc::mach_msg_type_number_t) =
        (0, std::ptr::null_mut(), 0);
    // SAFETY: valid out-pointers; on success the kernel maps `count` integers at `info`, four ticks per processor.
    if unsafe { libc::host_processor_info(host, libc::PROCESSOR_CPU_LOAD_INFO, &mut cpus, &mut info, &mut count) }
        != libc::KERN_SUCCESS
    {
        return None;
    }
    // SAFETY: `count` integers at `info`, as the call returned them.
    let ticks = unsafe { std::slice::from_raw_parts(info, count as usize) };
    let busy = ticks
        .as_chunks::<{ libc::CPU_STATE_MAX as usize }>()
        .0
        .iter()
        .map(|t| {
            [libc::CPU_STATE_USER, libc::CPU_STATE_SYSTEM, libc::CPU_STATE_NICE]
                .iter()
                .map(|&s| t[s as usize] as u32 as u64)
                .sum::<u64>()
        })
        .sum();
    // SAFETY: the region the call mapped into this task, unmapped once; `ticks` is not used after it.
    unsafe {
        libc::vm_deallocate(
            libc::mach_task_self(),
            info as libc::vm_address_t,
            count as libc::vm_size_t * std::mem::size_of::<libc::integer_t>(),
        )
    };
    Some(Busy(busy))
}

#[cfg(target_os = "linux")]
pub fn host_busy() -> Option<Busy> {
    proc_stat_busy(&std::fs::read_to_string("/proc/stat").ok()?)
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn host_busy() -> Option<Busy> {
    None
}

/// The busy ticks of `/proc/stat`'s first line: `cpu user nice system idle iowait irq softirq steal …`.
#[cfg(any(target_os = "linux", test))]
fn proc_stat_busy(stat: &str) -> Option<Busy> {
    let line = stat.lines().find(|l| l.starts_with("cpu "))?;
    let v: Vec<u64> = line.split_whitespace().skip(1).map(|x| x.parse().ok()).collect::<Option<_>>()?;
    (v.len() >= 8).then(|| Busy(v[0] + v[1] + v[2] + v[5] + v[6] + v[7]))
}

/// Whether this host counts a child's instructions (`Run::instructions`): a trivial child's run, once per process.
pub fn counts_instructions() -> bool {
    static COUNTS: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *COUNTS.get_or_init(|| run_measured(Command::new("sh").args(["-c", ":"])).is_ok_and(|r| r.instructions.is_some()))
}

/// Run an untimed child (a suite's query) to its end with captured output, killed after `timeout`: a hung answer
/// fails the suite instead of stalling it, and says where it was (`TimedOut::stacks`). Ctrl+C ends the wait too.
pub fn run_within(cmd: &mut Command, timeout: Duration) -> Result<Run> {
    let counting = counters::Counting::arm(cmd);
    let mut p = Piped::spawn(cmd)?;
    let counters = counting.started();
    let pid = p.child.id();
    let mut peak: Option<u64> = None;
    let mut polls = 0u32;
    loop {
        // The lifetime peak only grows, so the last sample before the exit is the peak but for its last 50 ms.
        if polls.is_multiple_of(25)
            && let Some(m) = memory(pid)
        {
            peak = Some(peak.map_or(m.peak_footprint, |p| p.max(m.peak_footprint)));
        }
        polls = polls.wrapping_add(1);
        if has_exited(&mut p.child).context("waitid")? {
            break;
        }
        if p.start.elapsed() > timeout || INTERRUPTED.load(Ordering::SeqCst) {
            // A child past its timeout is sampled before the kill, still our unreaped child: the error says where it
            // hung, which a rerun that answers in seconds cannot tell.
            let stacks = if INTERRUPTED.load(Ordering::SeqCst) { None } else { stacks_of(pid) };
            let _ = p.child.kill();
            let _ = p.child.wait();
            check_interrupt()?;
            return Err(TimedOut { what: format!("{cmd:?}"), seconds: timeout.as_secs_f64(), stacks }.into());
        }
        std::thread::sleep(Duration::from_millis(2));
    }
    let (code, cpu, max_rss_bytes, counted) = wait_with_usage(&mut p.child, counters)?;
    let (instructions, cycles) = counted.map_or((None, None), |(i, c)| (Some(i), Some(c)));
    Ok(Run { peak_footprint: peak, cpu, max_rss_bytes, instructions, cycles, ..p.finish(code) })
}

/// Whether `child` has exited, without reaping it: its pid stays a zombie of ours, so its counters can still be read
/// (`wait_with_usage`).
#[cfg(unix)]
fn has_exited(child: &mut Child) -> std::io::Result<bool> {
    exited_unreaped(child.id() as libc::pid_t, ExitWait::Poll)
}

#[cfg(not(unix))]
fn has_exited(child: &mut Child) -> std::io::Result<bool> {
    // Windows reaps nothing: the exit status stays readable after `try_wait`.
    Ok(child.try_wait()?.is_some())
}

/// Whether `exited_unreaped` waits for the exit or only looks.
#[cfg(unix)]
#[derive(Clone, Copy, PartialEq)]
enum ExitWait {
    Block,
    Poll,
}

/// Whether `pid`, our unreaped child, has exited, leaving it a zombie of ours (`waitid` with `WNOWAIT`): until a
/// `wait4` reaps it no other process can take its pid, so its counters can still be read and a signal to it reaches
/// no other process. `Block` waits for the exit (always true then), `Poll` only looks; an interrupted call is retried.
/// The one probe of `run_within`, `watch` and `counters`.
#[cfg(unix)]
fn exited_unreaped(pid: libc::pid_t, wait: ExitWait) -> std::io::Result<bool> {
    let flags = libc::WEXITED | libc::WNOWAIT | if wait == ExitWait::Poll { libc::WNOHANG } else { 0 };
    loop {
        // SAFETY: a zeroed siginfo_t is valid (XNU leaves it untouched under WNOHANG while the child runs); waitid
        // fills it for our own child.
        let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
        // SAFETY: P_PID of our own child, a valid out-pointer.
        if unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, flags) } == 0 {
            // An unchanged child under WNOHANG leaves `si_pid` zero.
            // SAFETY: waitid wrote `info`.
            return Ok(unsafe { info.si_pid() } != 0);
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// The exit code of a child as a shell gives it on a platform without `wait4`: its own, or -1.
#[cfg(not(unix))]
fn exit_code(status: std::process::ExitStatus) -> i32 {
    status.code().unwrap_or(-1)
}

/// A child `run_within` killed at its timeout: a caller that reports it as a cell (`>300`) tells it from other errors.
#[derive(Debug)]
pub struct TimedOut {
    pub what: String,
    pub seconds: f64,
    /// Where the child was when its time ran out, where the platform samples a process (`stacks_of`).
    pub stacks: Option<Stacks>,
}

/// The stacks of a process sampled for a few seconds: the report's file and the leaf frames it counted most.
#[derive(Debug, Clone)]
pub struct Stacks {
    pub path: std::path::PathBuf,
    /// The first lines of the report's "Sort by top of stack": each leaf frame with the samples it was on top in,
    /// threads waiting for work (`__psynch_cvwait`) beside the one that hangs or spins.
    pub top: Vec<String>,
}

impl std::fmt::Display for TimedOut {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} did not finish in {} s", self.what, self.seconds)?;
        if let Some(s) = &self.stacks {
            write!(f, "; its stacks then: {}, on top most often:", s.path.display())?;
            for line in &s.top {
                write!(f, "\n  {line}")?;
            }
        }
        Ok(())
    }
}

/// The stacks of `pid`, our unreaped child (`watch::sample`, macOS `sample`); None elsewhere or when it fails.
fn stacks_of(pid: u32) -> Option<Stacks> {
    #[cfg(unix)]
    {
        // How many leaf frames a `TimedOut` names.
        const TOP_FRAMES: usize = 12;
        let path = watch::sample(pid as libc::pid_t)?;
        let top = top_of_stack(&std::fs::read_to_string(&path).unwrap_or_default(), TOP_FRAMES);
        Some(Stacks { path, top })
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        None
    }
}

/// The first `n` frames of a `sample` report's "Sort by top of stack" section, their spacing collapsed.
#[cfg(unix)]
fn top_of_stack(report: &str, n: usize) -> Vec<String> {
    report
        .lines()
        .skip_while(|l| !l.starts_with("Sort by top of stack"))
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .take(n)
        .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect()
}

impl std::error::Error for TimedOut {}

type Pipe = std::thread::JoinHandle<Vec<u8>>;

/// A started child whose pipes drain while it runs: a full pipe would stall it (and a timed stall would be measured).
struct Piped {
    start: Instant,
    child: Child,
    out: Pipe,
    err: Pipe,
}

impl Piped {
    fn spawn(cmd: &mut Command) -> Result<Piped> {
        fn reader(mut r: impl Read + Send + 'static) -> Pipe {
            std::thread::spawn(move || {
                let mut b = Vec::new();
                let _ = r.read_to_end(&mut b);
                b
            })
        }
        cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
        let start = Instant::now();
        let mut child = cmd.spawn().with_context(|| format!("cannot start {cmd:?}"))?;
        let (out, err) =
            (reader(child.stdout.take().expect("piped stdout")), reader(child.stderr.take().expect("piped stderr")));
        Ok(Piped { start, child, out, err })
    }

    /// The run of the exited child: wall time from spawn to now, its output.
    fn finish(self, code: i32) -> Run {
        let wall = self.start.elapsed();
        Run {
            wall,
            code,
            stdout: self.out.join().unwrap_or_default(),
            stderr: self.err.join().unwrap_or_default(),
            ..Run::default()
        }
    }
}

/// stdout of an untimed helper command (git, ps, sysctl); `None` when it cannot start or fails.
pub fn output(cmd: &mut Command) -> Option<String> {
    let o = cmd.stdin(Stdio::null()).stderr(Stdio::null()).output().ok()?;
    o.status.success().then(|| String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The exit code, CPU time, peak RSS and (instructions, cycles) of the exited child. The counters are read before
/// the child is reaped: until `wait4` its pid is a zombie of ours that no other process can take.
#[cfg(unix)]
fn wait_with_usage(
    child: &mut Child,
    counters: counters::Started,
) -> Result<(i32, Option<Duration>, Option<u64>, Option<(u64, u64)>)> {
    let pid = child.id() as libc::pid_t;
    let counted = counters.read(pid);
    let mut status: libc::c_int = 0;
    // SAFETY: a zeroed rusage is a valid value; wait4 writes it for the child it reaps.
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    loop {
        // SAFETY: pid is our own unreaped child; status and usage are valid out-pointers.
        let r = unsafe { libc::wait4(pid, &mut status, 0, &mut usage) };
        if r == pid {
            break;
        }
        let e = std::io::Error::last_os_error();
        if e.kind() != std::io::ErrorKind::Interrupted {
            return Err(e).context("wait4");
        }
    }
    let time = |t: libc::timeval| Duration::from_secs(t.tv_sec as u64) + Duration::from_micros(t.tv_usec as u64);
    // Bytes on macOS, KiB on Linux.
    let rss = usage.ru_maxrss as u64 * if cfg!(target_os = "macos") { 1 } else { 1024 };
    let code = if libc::WIFEXITED(status) { libc::WEXITSTATUS(status) } else { 128 + libc::WTERMSIG(status) };
    let cpu = time(usage.ru_utime) + time(usage.ru_stime);
    Ok((code, Some(cpu), Some(rss), counted))
}

#[cfg(not(unix))]
fn wait_with_usage(
    child: &mut Child,
    _: counters::Started,
) -> Result<(i32, Option<Duration>, Option<u64>, Option<(u64, u64)>)> {
    let status = child.wait()?;
    Ok((exit_code(status), None, None, None))
}

/// The hardware counters of one timed child: instructions retired and cycles. The two platforms count different
/// things, so compare counts of one platform only:
/// - macOS: the process alone, user and kernel together (XNU's `recount_usage_instructions` sums every level), so
///   syscalls and page faults (an mmapped shard's first touch) count; its children do not. So does each preemption:
///   about 14 000 instructions per involuntary context switch (`ru_nivcsw`; a shell loop of 10⁵ steps, 20 runs at
///   load 88: correlation 0.99, 5 to 1 745 switches), so a loaded host adds a few percent to a run's count
///   (docs/pitfalls/a-process-s-instruction-count-on-macos.md).
/// - Linux: user space alone (`exclude_kernel`), the process and its children (`inherit`).
///
/// macOS keeps the `rusage_info` of an exited process until it is reaped: `waitid(WNOWAIT)` waits for the exit
/// without reaping, `proc_pid_rusage(RUSAGE_INFO_V4)` reads `ri_instructions` and `ri_cycles` of the zombie (no root
/// needed), then `wait4` reaps it. They are the process's own, not its children's (`ri_child_*` has times only).
///
/// Linux counts with `perf_event_open`: the forked child, before its exec, opens an instructions and a cycles counter
/// on itself (`exclude_kernel`, `exclude_hv`, `inherit` into its threads and children, `enable_on_exec`, so nothing
/// before the exec counts) and passes both descriptors to the parent over a socket pair (`SCM_RIGHTS`). Nothing waits
/// across the fork: `spawn` returns only after the exec, by which time the message is queued, so the parent reads it
/// without blocking; a child that could not open them (seccomp in Docker, `perf_event_paranoid`, no PMU in a VM) sends
/// nothing and the run has `None`. A count the kernel multiplexed (running shorter than enabled) is `None` too.
mod counters {
    #[cfg(target_os = "linux")]
    pub use linux::{Counting, Started};

    #[cfg(not(target_os = "linux"))]
    pub struct Counting;
    #[cfg(not(target_os = "linux"))]
    pub struct Started;

    #[cfg(not(target_os = "linux"))]
    impl Counting {
        pub fn arm(_: &mut std::process::Command) -> Counting {
            Counting
        }
        pub fn started(self) -> Started {
            Started
        }
    }

    /// Waits for `pid`, our unreaped child, to exit, leaving it a zombie for `wait4`; false on an error.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    fn exited(pid: libc::pid_t) -> bool {
        super::exited_unreaped(pid, super::ExitWait::Block).unwrap_or(false)
    }

    #[cfg(target_os = "macos")]
    impl Started {
        /// Waits for `pid`, our unreaped child, to exit and reads its counters; it stays a zombie for `wait4`.
        pub fn read(self, pid: libc::pid_t) -> Option<(u64, u64)> {
            if !exited(pid) {
                return None;
            }
            // SAFETY: a zeroed rusage_info_v4 is valid; proc_pid_rusage writes one of its flavor into it.
            let mut ri: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
            let r = unsafe {
                libc::proc_pid_rusage(pid, libc::RUSAGE_INFO_V4, (&mut ri as *mut libc::rusage_info_v4).cast())
            };
            (r == 0 && ri.ri_instructions > 0).then_some((ri.ri_instructions, ri.ri_cycles))
        }
    }

    // Read by `wait_with_usage` of unix alone; Windows' never reads counters.
    #[cfg(all(unix, not(any(target_os = "macos", target_os = "linux"))))]
    impl Started {
        pub fn read(self, _: i32) -> Option<(u64, u64)> {
            None
        }
    }

    #[cfg(target_os = "linux")]
    mod linux {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::process::CommandExt;

        /// `perf_event_attr` up to `PERF_ATTR_SIZE_VER5` (112 bytes), the fields set here named.
        #[repr(C)]
        struct Attr {
            kind: u32,
            size: u32,
            config: u64,
            sample_period: u64,
            sample_type: u64,
            read_format: u64,
            flags: u64,
            rest: [u64; 8],
        }

        const PERF_TYPE_HARDWARE: u32 = 0;
        /// `PERF_COUNT_HW_INSTRUCTIONS`, `PERF_COUNT_HW_CPU_CYCLES`.
        const EVENTS: [u64; 2] = [1, 0];
        /// `PERF_FORMAT_TOTAL_TIME_ENABLED | PERF_FORMAT_TOTAL_TIME_RUNNING`: a read is (value, enabled, running).
        const READ_FORMAT: u64 = 1 | 2;
        /// disabled, inherit, exclude_kernel, exclude_hv, enable_on_exec.
        const FLAGS: u64 = 1 | 1 << 1 | 1 << 5 | 1 << 6 | 1 << 12;
        const PERF_FLAG_FD_CLOEXEC: libc::c_ulong = 8;
        /// Room for the control message of two descriptors.
        const CMSG_BYTES: usize = 64;

        /// A socket pair whose child end the command's pre-exec hook sends the counters over.
        pub struct Counting(Option<OwnedFd>);
        /// The counters of the started child, if it sent them.
        pub struct Started(Option<[OwnedFd; 2]>);

        impl Counting {
            /// Hooks `cmd` to open the counters in its child. The child end lives in the hook (closed on exec in the
            /// child, `SOCK_CLOEXEC`), so a reused command never sends to a descriptor number closed since.
            pub fn arm(cmd: &mut std::process::Command) -> Counting {
                let mut fds = [0; 2];
                // SAFETY: two slots for the pair.
                if unsafe {
                    libc::socketpair(libc::AF_UNIX, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0, fds.as_mut_ptr())
                } != 0
                {
                    return Counting(None);
                }
                // SAFETY: socketpair just opened both; each is owned once.
                let (parent, child) = unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) };
                // SAFETY: the hook runs between fork and exec and only makes system calls on stack memory: no
                // allocation, no lock.
                unsafe {
                    cmd.pre_exec(move || {
                        send_counters(child.as_raw_fd());
                        Ok(())
                    });
                }
                Counting(Some(parent))
            }

            /// After `spawn` returned (the child has exec'd): the descriptors it sent, without waiting.
            pub fn started(self) -> Started {
                Started(self.0.and_then(|s| receive(s.as_raw_fd())))
            }
        }

        impl Started {
            /// The totals once `pid` has exited (its inherited counts are folded in at exit); the caller reaps it.
            pub fn read(self, pid: libc::pid_t) -> Option<(u64, u64)> {
                let fds = self.0?;
                if !super::exited(pid) {
                    return None;
                }
                let read = |fd: &OwnedFd| {
                    let mut v = [0u64; 3];
                    // SAFETY: room for (value, enabled, running).
                    let n = unsafe { libc::read(fd.as_raw_fd(), v.as_mut_ptr().cast(), 24) };
                    (n == 24 && v[1] > 0 && v[2] == v[1]).then_some(v[0])
                };
                Some((read(&fds[0])?, read(&fds[1])?)).filter(|&(i, _)| i > 0)
            }
        }

        /// In the forked child: both counters on itself, sent together or not at all, then closed here (the
        /// parent's copies keep them).
        fn send_counters(sock: libc::c_int) {
            let mut fds = [-1; 2];
            for (fd, config) in fds.iter_mut().zip(EVENTS) {
                let attr = Attr {
                    kind: PERF_TYPE_HARDWARE,
                    size: std::mem::size_of::<Attr>() as u32,
                    config,
                    sample_period: 0,
                    sample_type: 0,
                    read_format: READ_FORMAT,
                    flags: FLAGS,
                    rest: [0; 8],
                };
                // SAFETY: a valid attr; pid 0 and cpu -1 count this process on any CPU.
                *fd = unsafe {
                    libc::syscall(libc::SYS_perf_event_open, &attr as *const Attr, 0, -1, -1, PERF_FLAG_FD_CLOEXEC)
                } as libc::c_int;
            }
            if fds.iter().all(|&fd| fd >= 0) {
                let mut env = Envelope::default();
                // SAFETY: the header points into `env`, which outlives sendmsg; the control message of two ints fits
                // its space.
                unsafe {
                    let msg = env.header(libc::CMSG_SPACE(8) as usize);
                    let c = libc::CMSG_FIRSTHDR(&msg);
                    (*c).cmsg_level = libc::SOL_SOCKET;
                    (*c).cmsg_type = libc::SCM_RIGHTS;
                    (*c).cmsg_len = libc::CMSG_LEN(8) as _;
                    std::ptr::copy_nonoverlapping(fds.as_ptr().cast::<u8>(), libc::CMSG_DATA(c), 8);
                    libc::sendmsg(sock, &msg, libc::MSG_DONTWAIT);
                }
            }
            for fd in fds.into_iter().filter(|&fd| fd >= 0) {
                // SAFETY: opened above, closed once.
                unsafe { libc::close(fd) };
            }
        }

        /// The buffers of a one-byte message with room for two descriptors, on the stack of who sends or receives it.
        #[derive(Default)]
        struct Envelope {
            byte: [u8; 1],
            space: [u64; CMSG_BYTES / 8],
            iov: Option<libc::iovec>,
        }

        impl Envelope {
            /// A header over this envelope's byte and `control` bytes of its space; valid while the envelope is
            /// neither moved nor dropped.
            fn header(&mut self, control: usize) -> libc::msghdr {
                let iov = self.iov.insert(libc::iovec { iov_base: self.byte.as_mut_ptr().cast(), iov_len: 1 });
                // SAFETY: a zeroed msghdr is valid: no name, no buffers until set here.
                let mut msg: libc::msghdr = unsafe { std::mem::zeroed() };
                msg.msg_iov = iov;
                msg.msg_iovlen = 1;
                msg.msg_control = self.space.as_mut_ptr().cast();
                msg.msg_controllen = control as _;
                msg
            }
        }

        /// The two descriptors queued on `sock`, if any.
        fn receive(sock: libc::c_int) -> Option<[OwnedFd; 2]> {
            let mut env = Envelope::default();
            // SAFETY: the header points into `env`, which outlives recvmsg; the kernel installs the descriptors
            // (close-on-exec) and they are owned once below.
            unsafe {
                let mut msg = env.header(CMSG_BYTES);
                if libc::recvmsg(sock, &mut msg, libc::MSG_DONTWAIT | libc::MSG_CMSG_CLOEXEC) < 1 {
                    return None;
                }
                let c = libc::CMSG_FIRSTHDR(&msg);
                if c.is_null()
                    || (*c).cmsg_level != libc::SOL_SOCKET
                    || (*c).cmsg_type != libc::SCM_RIGHTS
                    || (*c).cmsg_len as usize != libc::CMSG_LEN(8) as usize
                {
                    return None;
                }
                let mut fds = [0 as libc::c_int; 2];
                std::ptr::copy_nonoverlapping(libc::CMSG_DATA(c), fds.as_mut_ptr().cast::<u8>(), 8);
                Some([OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])])
            }
        }
    }
}

/// The memory of a live process, in bytes. The physical footprint is what macOS charges the process: its private and
/// dirty pages, compressed or not, without the clean pages of a file it maps (Activity Monitor's "Memory"). The
/// resident size counts those mapped file pages too, so an mmapped index makes it large.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Memory {
    pub footprint: u64,
    pub peak_footprint: u64,
    pub resident: u64,
}

/// The memory of `pid` now and the peak of its footprint (`proc_pid_rusage`, macOS); `None` elsewhere or on an error.
#[cfg(target_os = "macos")]
pub fn memory(pid: u32) -> Option<Memory> {
    // SAFETY: a zeroed rusage_info_v4 is valid; proc_pid_rusage writes one of its flavor into it.
    let mut ri: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
    let r = unsafe {
        libc::proc_pid_rusage(pid as libc::pid_t, libc::RUSAGE_INFO_V4, (&mut ri as *mut libc::rusage_info_v4).cast())
    };
    (r == 0).then_some(Memory {
        footprint: ri.ri_phys_footprint,
        peak_footprint: ri.ri_lifetime_max_phys_footprint,
        resident: ri.ri_resident_size,
    })
}

/// The memory of `pid` from `/proc/PID/status` (Linux): its resident size now (`VmRSS`) as its footprint and resident
/// size, and its high-water mark (`VmHWM`, what `wait4` reports as `ru_maxrss`) as the peak.
#[cfg(target_os = "linux")]
pub fn memory(pid: u32) -> Option<Memory> {
    let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    status_memory(&status)
}

/// `VmRSS` and `VmHWM` of a `/proc/PID/status`, in bytes.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn status_memory(status: &str) -> Option<Memory> {
    let kb = |name: &str| -> Option<u64> { status.lines().find_map(|l| l.strip_prefix(name))?.split_whitespace().next()?.parse().ok() };
    let (rss, hwm) = (kb("VmRSS:")? * 1024, kb("VmHWM:")? * 1024);
    Some(Memory { footprint: rss, peak_footprint: hwm, resident: rss })
}

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
pub fn memory(_: u32) -> Option<Memory> {
    None
}

/// The 1-minute load average (`None` where the OS has none).
pub fn load_average() -> Option<f64> {
    #[cfg(unix)]
    {
        let mut l = [0f64; 3];
        // SAFETY: three slots for three averages.
        (unsafe { libc::getloadavg(l.as_mut_ptr(), 3) } >= 1).then_some(l[0])
    }
    #[cfg(not(unix))]
    None
}

/// Logical CPUs online, as Python's `os.cpu_count()` counts them (not the cgroup quota): the `host` key must agree
/// with the results filed by the Python suites.
pub fn cpu_count() -> usize {
    #[cfg(unix)]
    {
        // SAFETY: sysconf has no preconditions.
        let n = unsafe { libc::sysconf(libc::_SC_NPROCESSORS_ONLN) };
        if n > 0 {
            return n as usize;
        }
    }
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Is a process with this id alive (ours or another user's)?
pub fn pid_alive(pid: u32) -> bool {
    #[cfg(unix)]
    {
        // SAFETY: signal 0 checks existence and permission only.
        unsafe {
            libc::kill(pid as libc::pid_t, 0) == 0
                || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM)
        }
    }
    #[cfg(not(unix))]
    {
        let _ = pid;
        false
    }
}

static INTERRUPTED: AtomicBool = AtomicBool::new(false);

/// Ctrl+C no longer ends this process at once: the children die of it, their runs fail, and every scene's restore
/// (a `Drop`) runs on the way out. A handler, not `SIG_IGN`: an ignored signal would stay ignored in the children.
pub fn catch_interrupt() {
    #[cfg(unix)]
    {
        extern "C" fn on_interrupt(_: libc::c_int) {
            INTERRUPTED.store(true, Ordering::SeqCst);
        }
        // SAFETY: the handler only stores an atomic.
        unsafe { libc::signal(libc::SIGINT, on_interrupt as *const () as libc::sighandler_t) };
    }
}

/// SIGTERM and SIGHUP stop this process as Ctrl+C does (`catch_interrupt`): a `timeout`, a closed terminal or a
/// harness that ends a command lets its restores and the state it holds (a run on a host, a ticket) go first.
pub fn catch_terminate() {
    #[cfg(unix)]
    {
        extern "C" fn on_terminate(_: libc::c_int) {
            INTERRUPTED.store(true, Ordering::SeqCst);
        }
        for signal in [libc::SIGTERM, libc::SIGHUP] {
            // SAFETY: the handler only stores an atomic.
            unsafe { libc::signal(signal, on_terminate as *const () as libc::sighandler_t) };
        }
    }
}

/// Fails once Ctrl+C was pressed, or SIGTERM or SIGHUP came (`catch_terminate`): the waits of a scene check it between
/// their sleeps.
pub fn check_interrupt() -> Result<()> {
    if INTERRUPTED.load(Ordering::SeqCst) {
        bail!("interrupted");
    }
    Ok(())
}

/// Sleep, ending early with an error on Ctrl+C.
pub fn sleep(d: Duration) -> Result<()> {
    let end = Instant::now() + d;
    while Instant::now() < end {
        check_interrupt()?;
        std::thread::sleep((end - Instant::now()).min(Duration::from_millis(100)));
    }
    check_interrupt()
}

/// One row of `ps`.
#[derive(Debug, Clone, PartialEq)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub cpu_percent: f64,
    pub command: String,
}

/// Every process with its parent and its share of a core right now (`ps`; empty where there is none).
pub fn processes() -> Vec<Process> {
    let Some(out) = output(Command::new("ps").args(["-axo", "pid=,ppid=,%cpu=,comm="])) else { return Vec::new() };
    parse_ps(&out)
}

fn parse_ps(out: &str) -> Vec<Process> {
    out.lines()
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let pid = parts.next()?.parse().ok()?;
            let ppid = parts.next()?.parse().ok()?;
            let cpu_percent = parts.next()?.replace(',', ".").parse().ok()?;
            let command = parts.collect::<Vec<_>>().join(" ");
            Some(Process { pid, ppid, cpu_percent, command })
        })
        .collect()
}

/// Processes at or above `min_cpu` percent of a core, this process, its ancestors (the agent's shell, cargo) and its
/// descendants left out.
pub fn busy_processes(all: &[Process], me: u32, min_cpu: f64) -> Vec<String> {
    let parent = |pid: u32| all.iter().find(|p| p.pid == pid).map(|p| p.ppid);
    let mut mine = vec![me];
    let mut at = me;
    while let Some(p) = parent(at).filter(|&p| p > 1 && !mine.contains(&p)) {
        mine.push(p);
        at = p;
    }
    let descends = |mut pid: u32| {
        for _ in 0..64 {
            if pid == me {
                return true;
            }
            match parent(pid) {
                Some(p) if p > 1 && p != pid => pid = p,
                _ => return false,
            }
        }
        false
    };
    all.iter()
        .filter(|p| p.cpu_percent >= min_cpu && !mine.contains(&p.pid) && !descends(p.pid))
        .map(|p| format!("{}% pid {} {}", p.cpu_percent, p.pid, p.command))
        .collect()
}

#[cfg(test)]
mod tests {

    /// Linux's peak is the high-water mark of `/proc/PID/status`.
    #[test]
    fn a_linux_status_gives_the_resident_size_and_its_high_water_mark() {
        let m = super::status_memory("Name:\tx\nVmHWM:\t    2048 kB\nVmRSS:\t    1024 kB\n").unwrap();
        assert_eq!((m.footprint, m.peak_footprint, m.resident), (1024 * 1024, 2048 * 1024, 1024 * 1024));
        assert!(super::status_memory("Name:\tx\n").is_none());
    }

    /// `run_within` samples the child's footprint while it runs: a child that lives long enough has a peak.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_child_waited_for_within_a_limit_has_its_peak_footprint() {
        use super::*;
        let run = run_within(Command::new("sh").args(["-c", "sleep 0.3"]), Duration::from_secs(20)).unwrap();
        assert_eq!(run.code, 0);
        assert!(run.peak_footprint.is_some_and(|p| p > 0), "{:?}", run.peak_footprint);
    }

    /// `run_within` reads its child's CPU, exit code and counters from `wait4` as `run_measured` does: a sleeping
    /// child's CPU is below its wall, an exit code and a signal come as a shell gives them, and instructions where the
    /// host counts them.
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_child_waited_for_within_a_limit_has_its_cpu_code_and_counters() {
        use super::*;
        let run = run_within(Command::new("sh").args(["-c", "sleep 0.3"]), Duration::from_secs(20)).unwrap();
        // A child that only sleeps spends next to no CPU however long it lives: the time is its own, not the host's.
        assert!(run.cpu.is_some_and(|c| c < run.wall), "{:?} of {:?}", run.cpu, run.wall);
        assert_eq!(run_within(Command::new("sh").args(["-c", "exit 3"]), Duration::from_secs(20)).unwrap().code, 3);
        // Its counters where the host counts them, read before the reap as `run_measured` reads them.
        let busy = run_within(Command::new("sh").args(["-c", "i=0; while [ $i -lt 20000 ]; do i=$((i+1)); done"]), Duration::from_secs(60)).unwrap();
        assert_eq!(busy.instructions.is_some_and(|i| i > 0), counts_instructions(), "{:?}", busy.instructions);
        assert_eq!(run_within(Command::new("sh").args(["-c", "kill -9 $$"]), Duration::from_secs(20)).unwrap().code, 128 + 9);
    }

    /// A child that waits for nothing that comes is killed after the window, with what it was, not waited for.
    #[cfg(unix)]
    #[test]
    fn a_child_that_does_no_work_for_a_window_is_killed() {
        let t = Instant::now();
        let err = run_watched(
            Command::new("sh").args(["-c", "echo waiting >&2; sleep 60; exit 0"]),
            Some(Duration::from_secs(1)),
        )
        .unwrap_err();
        let stalled = err.downcast_ref::<Stalled>().unwrap_or_else(|| panic!("{err:#}"));
        assert!(t.elapsed() < Duration::from_secs(20), "{:?}", t.elapsed());
        assert!(stalled.stall.processes >= 2 && stalled.stderr.contains("waiting"), "{stalled}");
        if let Some(stacks) = &stalled.stall.stacks {
            let _ = std::fs::remove_file(stacks);
        }
    }

    /// The window runs on blocked time: a tree runnable all along (a host without a CPU for it) never stalls, however
    /// many windows of wall pass; one blocked half of each tick stalls after twice the window; work of `FLOOR` or a
    /// process the tree starts restarts the window.
    #[cfg(unix)]
    #[test]
    fn a_tree_stalls_after_a_window_of_blocked_time() {
        use watch::{Clock, FLOOR, Reading};
        let ms = Duration::from_millis;
        let at = |work, runnable| Reading { work, runnable: ms(runnable) };
        let tick = ms(250);
        let ticks = |clock: &mut Clock, readings: &mut dyn FnMut(u64) -> Vec<(libc::pid_t, Reading)>| {
            (1..=1000).find(|&i| clock.tick(tick, 1, readings(i)))
        };
        assert_eq!(ticks(&mut Clock::new(ms(1000)), &mut |_| vec![(1, at(0, 0))]), Some(4), "asleep");
        assert_eq!(ticks(&mut Clock::new(ms(1000)), &mut |i| vec![(1, at(0, i * 125))]), Some(8), "blocked half");
        assert_eq!(ticks(&mut Clock::new(ms(1000)), &mut |i| vec![(1, at(0, i * 250))]), None, "starved");
        // Two threads runnable a whole tick each are no more than the tick.
        assert_eq!(ticks(&mut Clock::new(ms(1000)), &mut |i| vec![(1, at(0, i * 500))]), None, "two threads starved");
        let working = &mut |i: u64| vec![(1, at(i.min(8) * FLOOR, 0))];
        assert_eq!(ticks(&mut Clock::new(ms(1000)), working), Some(12), "working until tick 8");
        let starting = &mut |i: u64| (1..=i.min(6)).map(|p| (p as libc::pid_t, at(0, 0))).collect();
        assert_eq!(ticks(&mut Clock::new(ms(1000)), starting), Some(10), "starting a child until tick 6");
    }

    /// A child past its timeout is killed, and the error names the leaf frames its stacks were on most where the
    /// platform samples a process (macOS); the report's section is read up to its blank line.
    #[cfg(unix)]
    #[test]
    fn a_child_past_its_timeout_says_where_it_was() {
        let err = run_within(Command::new("perl").args(["-e", "while (1) {}"]), Duration::from_secs(1)).unwrap_err();
        let timed = err.downcast_ref::<TimedOut>().unwrap_or_else(|| panic!("{err:#}"));
        assert!(err.to_string().contains("did not finish in 1 s"), "{err}");
        if cfg!(target_os = "macos") {
            let stacks = timed.stacks.as_ref().unwrap_or_else(|| panic!("macOS samples a process: {err}"));
            assert!(!stacks.top.is_empty() && err.to_string().contains(&stacks.top[0]), "{err}");
            let _ = std::fs::remove_file(&stacks.path);
        } else {
            assert!(timed.stacks.is_none(), "{err}");
        }
        let report = "Call graph:\n    9 Thread_1\n\nSort by top of stack, same collapsed (when >= 5):\n        __psynch_cvwait  (in libsystem_kernel.dylib)        2620\n        spin  (in accio) + 4        655\n\nBinary Images:\n";
        assert_eq!(super::top_of_stack(report, 12), ["__psynch_cvwait (in libsystem_kernel.dylib) 2620", "spin (in accio) + 4 655"]);
        assert_eq!(super::top_of_stack(report, 1).len(), 1);
        assert!(super::top_of_stack("Sort by top of stack, same collapsed (when >= 5):\n\nBinary Images:\n", 12).is_empty());
    }

    /// A stall kills the tree it listed, the root and its descendants, and no process whose start is not the one
    /// listed with its pid: a pid gone and taken by another process keeps that process alive (#2155).
    #[cfg(any(target_os = "macos", target_os = "linux"))]
    #[test]
    fn a_stall_kills_the_tree_it_listed_and_no_pid_taken_since() {
        use watch::{kill_listed, start, tree};
        // Dead: gone, or a zombie its new parent has not reaped (a Linux container without an init reaps none).
        let dead = |pid: libc::pid_t| {
            let zombie = || {
                std::fs::read_to_string(format!("/proc/{pid}/stat"))
                    .is_ok_and(|s| s.rsplit_once(')').is_some_and(|(_, rest)| rest.split_whitespace().next() == Some("Z")))
            };
            let t = Instant::now();
            while start(pid).is_some() && !zombie() && t.elapsed() < Duration::from_secs(5) {
                std::thread::sleep(Duration::from_millis(10));
            }
            start(pid).is_none() || zombie()
        };
        // A root and its descendant, both listed.
        let mut root = Command::new("sh").args(["-c", "sleep 30; :"]).spawn().unwrap();
        let rpid = root.id() as libc::pid_t;
        let t = Instant::now();
        let mut listed = tree(rpid);
        while listed.len() < 2 && t.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(10));
            listed = tree(rpid);
        }
        assert_eq!(listed.len(), 2, "{listed:?}");
        assert!(listed.iter().all(|(_, s)| s.is_some()), "{listed:?}");
        // Another process under a listed pid: the same pid with another start.
        let mut other = Command::new("sleep").arg("30").spawn().unwrap();
        let opid = other.id() as libc::pid_t;
        let not_it = [(opid, start(opid).map(|s| s + 1)), (opid, None)];
        kill_listed(&not_it);
        std::thread::sleep(Duration::from_millis(100));
        assert!(other.try_wait().unwrap().is_none(), "a pid listed with another start or none lives");
        kill_listed(&listed);
        assert!(root.wait().unwrap().code().is_none(), "the root is killed by a signal");
        assert!(dead(listed[1].0), "the descendant is killed");
        other.kill().unwrap();
        other.wait().unwrap();
    }

    /// A tree that works in a child, its root only waiting (`cargo` on `rustc`), runs past the window to its end.
    #[cfg(unix)]
    #[test]
    fn a_tree_that_works_in_a_child_outlives_the_window() {
        let busy = r#"perl -e 'my $t = time + 3; while (time < $t) {}'; exit 0"#;
        let run = run_watched(Command::new("sh").args(["-c", busy]), Some(Duration::from_secs(1))).unwrap();
        assert!(run.code == 0 && run.wall >= Duration::from_secs(2), "{run:?}");
    }

    use super::*;

    fn command(program: &str) -> Command {
        Command::new(program)
    }

    #[test]
    fn a_nonzero_exit_is_not_a_fast_measurement() {
        let err = run_timed(command("sh").args(["-c", "echo out; exit 7"])).unwrap_err().to_string();
        assert!(err.contains("exited 7") && err.contains("out"), "{err}");
    }

    #[test]
    fn a_child_reports_its_own_cpu_time() {
        let run = run_timed(command("sh").args(["-c", "i=0; while [ $i -lt 200000 ]; do i=$((i+1)); done; echo done"]))
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "done");
        if cfg!(unix) {
            assert!(run.cpu.unwrap() > Duration::ZERO && run.max_rss_bytes.unwrap() > 0);
        }
    }

    /// A shell loop of 10⁵ iterations retires about ten times the instructions of one of 10⁴ (each over the shell's
    /// start, a loop of none); instructions and cycles come together or not at all, and macOS always has them. No
    /// bound on the spread from run to run: macOS counts the kernel's instructions of the process (`counters`), each
    /// preemption among them, and a loaded host preempts more
    /// (docs/pitfalls/a-process-s-instruction-count-on-macos.md).
    #[test]
    fn a_child_reports_its_instructions_and_cycles() {
        let counted = |n: u32| {
            let run = run_timed(command("sh").args(["-c", &format!("i=0; while [ $i -lt {n} ]; do i=$((i+1)); done")]))
                .unwrap();
            assert_eq!(run.instructions.is_some(), run.cycles.is_some(), "{run:?}");
            run.instructions.map(|i| (i as f64, run.cycles.unwrap()))
        };
        let Some((start, _)) = counted(0) else {
            if cfg!(target_os = "macos") {
                panic!("macOS has the counters");
            }
            return;
        };
        let small: Vec<f64> = (0..3).map(|_| counted(10_000).unwrap().0 - start).collect();
        let large: Vec<f64> = (0..3).map(|_| counted(100_000).unwrap().0 - start).collect();
        let ratio = crate::stats::median(&large) / crate::stats::median(&small);
        assert!((9.0..11.0).contains(&ratio), "{ratio}: {small:?} {large:?}");
        assert!(counted(100_000).unwrap().1 > 0);
    }

    /// macOS: a child's count is its own, read once it exited. The child (`counts_itself`) reads its own count as the
    /// last thing it does: the count read after a loop of 10⁸ steps holds that, and so does the count after a loop of
    /// 10⁷ steps run next, which stays below the first child's own. A read during a run gives less than the child's
    /// own; a read of a longer-lived process (this one) only grows from the first read to the second.
    #[cfg(target_os = "macos")]
    #[test]
    fn a_child_count_holds_what_the_child_counted_of_itself() {
        let exe = std::env::current_exe().unwrap();
        let counted = |steps: u64| {
            let mut child = Command::new(&exe);
            child.args(["--exact", "sys::tests::counts_itself", "--ignored", "--nocapture"]);
            let run = run_timed(child.env(COUNTED_STEPS, steps.to_string())).unwrap();
            let own: u64 = run
                .text()
                .lines()
                .find_map(|l| l.strip_prefix("own instructions "))
                .and_then(|n| n.trim().parse().ok())
                .unwrap_or_else(|| panic!("{}", run.text()));
            assert!(run.instructions.unwrap() >= own, "{run:?} against its own {own}");
            (run.instructions.unwrap(), own)
        };
        let (_, own_large) = counted(100_000_000);
        let (small, _) = counted(10_000_000);
        assert!(small < own_large, "the second child's {small} against the first child's own {own_large}");
    }

    /// The steps of `counts_itself`'s loop.
    #[cfg(target_os = "macos")]
    const COUNTED_STEPS: &str = "AB_PAIRS_COUNTED_STEPS";

    /// The child of `a_child_count_holds_what_the_child_counted_of_itself`: a loop of `COUNTED_STEPS` steps (10⁷
    /// alone), then the instructions its process retired so far, on stdout.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "the child of a_child_count_holds_what_the_child_counted_of_itself"]
    fn counts_itself() {
        let steps: u64 = std::env::var(COUNTED_STEPS).ok().and_then(|s| s.parse().ok()).unwrap_or(10_000_000);
        let mut x = 0u64;
        for i in 0..steps {
            x = std::hint::black_box(x.wrapping_add(i));
        }
        // SAFETY: a zeroed rusage_info_v4 is valid; proc_pid_rusage writes one of its flavor into it.
        let mut ri: libc::rusage_info_v4 = unsafe { std::mem::zeroed() };
        let r = unsafe {
            libc::proc_pid_rusage(
                std::process::id() as libc::pid_t,
                libc::RUSAGE_INFO_V4,
                (&mut ri as *mut libc::rusage_info_v4).cast(),
            )
        };
        assert_eq!(r, 0);
        println!("own instructions {}", ri.ri_instructions);
    }

    /// The host's busy time counts the child (a CPU-bound child's run is at least its own CPU, to a tick per core) and
    /// the rest of the host as foreign: a thread of this process spinning through a sleeping child's run is in its
    /// `foreign_cpu`, as much as the thread got of a core, to a tick per core. A loaded host only adds to both, so the
    /// bounds are lower ones. Unix only: the children are `sh` and the spinner's CPU is `libc`'s thread clock.
    #[cfg(unix)]
    #[test]
    fn a_run_sees_the_host_busy_beside_it() {
        if host_busy().is_none() {
            if cfg!(any(target_os = "macos", target_os = "linux")) {
                panic!("macOS and Linux account the host's CPU");
            }
            return;
        }
        let slack = HOST_TICK * cpu_count() as u32;
        let before = host_busy().unwrap();
        let run = run_timed(command("sh").args(["-c", "i=0; while [ $i -lt 300000 ]; do i=$((i+1)); done"])).unwrap();
        let busy = host_busy().unwrap().since(before);
        assert!(busy + slack >= run.cpu.unwrap(), "the host's {busy:?} holds the child's {:?}", run.cpu);
        assert!(
            busy <= (run.wall + Duration::from_millis(5)) * cpu_count() as u32 + slack,
            "the host's {busy:?} in {:?}",
            run.wall
        );
        assert!(run.foreign_cpu.is_some(), "{run:?}");
        let stop = std::sync::Arc::new(AtomicBool::new(false));
        let spinning = stop.clone();
        let spinner = std::thread::spawn(move || {
            let mut x = 0u64;
            while !spinning.load(Ordering::Relaxed) {
                x = std::hint::black_box(x.wrapping_add(1));
            }
            // SAFETY: a zeroed timespec is valid; the call fills it for this thread.
            let mut t: libc::timespec = unsafe { std::mem::zeroed() };
            unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut t) };
            Duration::new(t.tv_sec as u64, t.tv_nsec as u32)
        });
        std::thread::sleep(Duration::from_millis(20));
        let run = run_timed(command("sh").args(["-c", "sleep 0.5"])).unwrap();
        stop.store(true, Ordering::Relaxed);
        let spun = spinner.join().unwrap();
        let foreign = run.foreign_cpu.unwrap();
        // The spinner ran 20 ms before the child and a moment after it.
        let inside = spun.saturating_sub(Duration::from_millis(60));
        assert!(foreign + slack >= inside, "foreign {foreign:?} against the spinner's {spun:?} (slack {slack:?})");
        // No reading lags and jumps: the host has no more CPU in a run than its cores over its wall.
        assert!(foreign <= run.wall * cpu_count() as u32 + slack, "foreign {foreign:?} in {:?}", run.wall);
        assert!(run.foreign_cpu_ms().unwrap() >= 0.0);
    }

    #[test]
    fn proc_stat_counts_busy_ticks_and_not_idle() {
        let stat = "cpu  100 5 50 9000 70 3 2 1 0 0\ncpu0 50 2 25 4500 35 1 1 0 0 0\n";
        assert_eq!(proc_stat_busy(stat), Some(Busy(161)));
        assert_eq!(proc_stat_busy("cpu  1 2 3"), None);
        assert_eq!(Busy(161).since(Busy(100)), Duration::from_millis(610));
        assert_eq!(Busy(5).since(Busy(100)), Duration::ZERO, "a wrapped core is no busy time");
    }

    #[test]
    fn busy_leaves_out_this_process_its_ancestors_and_its_children() {
        let ps = parse_ps(
            "  1 0 0.0 launchd\n 10 1 90.0 zsh\n 20 10 99.0 cargo\n 30 20 0,5 accio-bench\n 40 30 150.0 accio\n 50 1 60.0 cc1\n 60 1 10.0 idle\n",
        );
        assert_eq!(ps[3].cpu_percent, 0.5);
        assert_eq!(busy_processes(&ps, 30, 50.0), vec!["60% pid 50 cc1".to_string()]);
    }
}
