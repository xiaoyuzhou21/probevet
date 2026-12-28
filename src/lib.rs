//! probevet — a bounded probe execution engine (zero dependencies, std only).
//!
//! Runs many external commands ("probes") through a bounded thread pool with
//! operational bounds on every axis that can otherwise hang or exhaust the
//! caller:
//!
//! - **No shell**: program + argv array are exec'd directly.
//! - **Per-probe timeout + batch global budget**: on Unix each child gets its
//!   own process group; on timeout the group is frozen (SIGSTOP) then killed
//!   (SIGKILL) *before* the leader is reaped, so ordinary descendants do not
//!   survive and the pgid is never signalled after reaping (pgid-reuse safe).
//! - **Output caps**: per-stream kept-bytes cap plus a discarded-bytes
//!   (flood) budget. Output beyond the cap is drained and counted; flooding
//!   past the discard budget terminates the probe as `OutputLimit` instead of
//!   burning unbounded reader CPU.
//! - **Bounded collect**: if the leader exits but a descendant keeps the
//!   pipes open, collection waits only `collect_grace`, then abandons the
//!   pipes and returns the partial output flagged `collect_abandoned`.
//!   The engine never waits for EOF indefinitely.
//! - **Environment allowlist**: env is cleared except an allowlist (`PATH`
//!   by default) plus explicit per-probe variables. Stdin is closed.
//! - **Deterministic log**: results return in input order; the log line has
//!   no timing/scheduling data, so identical probe output yields a
//!   byte-identical log across runs and worker counts.
//! - **Isolation tiers, fail-closed**: this build implements Tier 0 only
//!   (bounded execution). Requiring Tier 1+ refuses to spawn anything and
//!   says so in every result — it never silently downgrades.
//!
//! # What this is not
//!
//! Tier 0 is **not a security sandbox**. There is no filesystem, network,
//! syscall, CPU, memory or process-count isolation: a probe runs with the
//! caller's uid and can read/write whatever the caller can, use the network,
//! and a descendant that calls `setsid` escapes the process-group kill (the
//! engine still returns on time — liveness — but the escapee may keep
//! running — no containment). Do not run truly untrusted binaries expecting
//! containment. Do use it to probe many semi-trusted CLIs with bounded time,
//! memory, concurrency and output, e.g. `--help`/`--version` sweeps in CI or
//! agent tooling. See `SECURITY.md` in the repository for the full model.
//!
//! # Unsafe code
//!
//! `#![deny(unsafe_code)]` crate-wide. The single exception is a small Unix
//! FFI shim (`kill`, `getpgrp`, `fcntl` for `O_NONBLOCK`) with no external
//! dependency; each call site is audited and argument-checked (pgid > 1,
//! never our own group). Everything else, including process-group creation
//! (`CommandExt::process_group`), is safe std.

#![deny(unsafe_code)]

use std::io::Read;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Hard upper bound on worker threads, whatever the caller asks for.
pub const MAX_WORKERS: usize = 64;
/// Default per-stream kept-output cap.
pub const DEFAULT_CAP_BYTES: usize = 64 * 1024;
/// Default per-stream discarded-output (flood) budget.
pub const DEFAULT_DISCARD_BUDGET_BYTES: u64 = 16 * 1024 * 1024;

/// Isolation strength. Only `Tier0` is implemented in this build; higher
/// tiers exist in the API so callers can state a requirement and get a
/// fail-closed refusal instead of a silent downgrade.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum IsolationTier {
    /// Bounded execution: timeout, process-group kill (Unix), output caps,
    /// env allowlist, bounded collect. No FS/network/syscall isolation.
    Tier0 = 0,
    /// Resource limits (cgroup v2 / Job Objects). Not implemented.
    Tier1 = 1,
    /// OS isolation (namespaces/Landlock/seccomp/AppContainer). Not implemented.
    Tier2 = 2,
    /// VM/microVM. Not implemented, not planned in-process.
    Tier3 = 3,
}

impl IsolationTier {
    pub fn from_u8(v: u8) -> Option<Self> {
        match v {
            0 => Some(Self::Tier0),
            1 => Some(Self::Tier1),
            2 => Some(Self::Tier2),
            3 => Some(Self::Tier3),
            _ => None,
        }
    }
    pub fn label(&self) -> &'static str {
        match self {
            Self::Tier0 => "tier0",
            Self::Tier1 => "tier1",
            Self::Tier2 => "tier2",
            Self::Tier3 => "tier3",
        }
    }
}

/// The strongest tier this build can actually provide on this platform.
pub fn supported_tier() -> IsolationTier {
    IsolationTier::Tier0
}

/// Where a probe runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CwdPolicy {
    /// Inherit the engine process's working directory (default).
    Inherit,
    /// Run in this existing directory.
    Path(PathBuf),
    /// Fresh private scratch directory (0700 on Unix, exclusive create),
    /// removed afterwards; `TMPDIR`/`TEMP`/`TMP` point at it. This only
    /// avoids polluting the caller's directory — it is not confinement:
    /// absolute paths still reach the whole filesystem.
    Scratch,
}

/// One external command to run.
#[derive(Debug, Clone)]
pub struct ProbeSpec {
    /// Caller-chosen identifier, echoed in results/logs (sanitized there).
    pub id: String,
    pub program: PathBuf,
    pub args: Vec<String>,
    pub timeout: Duration,
    /// Bytes kept per stream (stdout and stderr separately).
    pub max_output_bytes: usize,
    /// Discarded bytes tolerated per stream before the probe is terminated
    /// as `OutputLimit`. Bounds flood CPU, which the kept-cap alone cannot.
    pub max_discarded_bytes: u64,
    /// Extra environment variables, on top of the engine allowlist.
    pub env: Vec<(String, String)>,
    pub cwd: CwdPolicy,
}

impl ProbeSpec {
    pub fn new(id: impl Into<String>, program: impl Into<PathBuf>, args: &[&str]) -> Self {
        ProbeSpec {
            id: id.into(),
            program: program.into(),
            args: args.iter().map(|s| s.to_string()).collect(),
            timeout: Duration::from_secs(5),
            max_output_bytes: DEFAULT_CAP_BYTES,
            max_discarded_bytes: DEFAULT_DISCARD_BUDGET_BYTES,
            env: Vec::new(),
            cwd: CwdPolicy::Inherit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeStatus {
    /// Exited with code 0.
    Ok,
    /// Exited non-zero (or by signal: code is None).
    NonZero(Option<i32>),
    /// Killed after exceeding the per-probe timeout.
    Timeout,
    /// Terminated for flooding past the discarded-output budget.
    OutputLimit,
    /// Batch global budget exhausted before spawn, or while running.
    BudgetExhausted,
    /// Engine received SIGINT/SIGTERM (when signal handlers are installed)
    /// or cancellation was requested; probe was terminated / not spawned.
    Cancelled,
    /// Could not be spawned (missing binary, permission, resource error...).
    SpawnError(String),
    /// Spec rejected before spawn (empty program, zero timeout, ...).
    InvalidSpec(String),
    /// Required isolation tier is not available; nothing was spawned.
    IsolationUnavailable {
        required: IsolationTier,
        available: IsolationTier,
    },
}

impl ProbeStatus {
    pub fn label(&self) -> String {
        match self {
            ProbeStatus::Ok => "ok".to_string(),
            ProbeStatus::NonZero(Some(c)) => format!("exit={c}"),
            ProbeStatus::NonZero(None) => "signal".to_string(),
            ProbeStatus::Timeout => "timeout".to_string(),
            ProbeStatus::OutputLimit => "output-limit".to_string(),
            ProbeStatus::BudgetExhausted => "budget-exhausted".to_string(),
            ProbeStatus::Cancelled => "cancelled".to_string(),
            ProbeStatus::SpawnError(_) => "spawn-error".to_string(),
            ProbeStatus::InvalidSpec(_) => "invalid-spec".to_string(),
            ProbeStatus::IsolationUnavailable { .. } => "isolation-unavailable".to_string(),
        }
    }
    pub fn is_ok(&self) -> bool {
        matches!(self, ProbeStatus::Ok)
    }
}

#[derive(Debug, Clone)]
pub struct ProbeResult {
    /// Position in the input list; results are sorted by this.
    pub index: usize,
    pub id: String,
    pub status: ProbeStatus,
    /// Kept stdout, at most `max_output_bytes`.
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    /// Total bytes observed (kept + discarded) up to return. If
    /// `collect_abandoned`, a descendant may have written more afterwards.
    pub stdout_total: u64,
    pub stderr_total: u64,
    pub truncated: bool,
    /// Leader exited (or was killed) but a descendant held a pipe past the
    /// collect grace; output is partial and the descendant may still run.
    pub collect_abandoned: bool,
    /// Scratch directory removal failed (left behind; path not reported to
    /// avoid leaking local layout into logs — check your temp dir).
    pub scratch_cleanup_failed: bool,
    /// Isolation tier actually provided (never silently below required:
    /// if required was higher, status is `IsolationUnavailable`).
    pub isolation: IsolationTier,
    /// Wall time of this probe. Deliberately excluded from the log line.
    pub duration: Duration,
}

impl ProbeResult {
    /// FNV-1a 64-bit fingerprint over kept stdout+stderr and total lengths.
    /// A change detector, not a cryptographic hash.
    pub fn fingerprint(&self) -> u64 {
        let mut h = fnv1a(&self.stdout);
        h = fnv1a_continue(h, &self.stderr);
        h = fnv1a_continue(h, &self.stdout_total.to_le_bytes());
        fnv1a_continue(h, &self.stderr_total.to_le_bytes())
    }

    /// One deterministic log line: same probe output => same line, always.
    /// (For `collect_abandoned` probes the observed totals can legitimately
    /// vary between runs; the flag is in the line so that is visible.)
    pub fn log_line(&self) -> String {
        format!(
            "{:04} {} status={} stdout={}B stderr={}B truncated={} abandoned={} tier={} fnv1a={:016x}",
            self.index,
            sanitize(&self.id),
            self.status.label(),
            self.stdout_total,
            self.stderr_total,
            self.truncated,
            self.collect_abandoned,
            self.isolation.label(),
            self.fingerprint(),
        )
    }
}

/// Engine configuration.
#[derive(Debug, Clone)]
pub struct EngineConfig {
    /// Max probes running concurrently; clamped to `1..=MAX_WORKERS`.
    pub workers: usize,
    /// Environment variable names copied from the parent process.
    /// Everything else is cleared. Default: `PATH` (plus Windows system
    /// essentials on Windows).
    pub env_allowlist: Vec<String>,
    /// Whole-batch wall-clock budget from `run_all` entry. Queued probes
    /// past the deadline are not spawned (`BudgetExhausted`); running
    /// probes are terminated at the deadline. Queue wait counts.
    pub global_budget: Option<Duration>,
    /// How long to wait for pipe EOF after the leader exits before
    /// abandoning collection (descendant holding the pipe).
    pub collect_grace: Duration,
    /// Minimum acceptable isolation. Above `supported_tier()` every probe
    /// is refused without spawning (fail-closed, never downgraded).
    pub required_isolation: IsolationTier,
    /// Install SIGINT/SIGTERM handlers (Unix) that cancel the batch:
    /// in-flight probes are terminated as a group, queued probes never
    /// spawn, results report `Cancelled`. A second signal exits the
    /// process immediately (130). Off by default because installing
    /// process-wide handlers is the embedder's decision; the CLI enables it.
    pub install_signal_handlers: bool,
}

impl Default for EngineConfig {
    fn default() -> Self {
        // Probing is wait-dominated (child startup + I/O), so oversubscribing
        // cores is right; 16 bounds process/memory pressure on small machines.
        #[allow(unused_mut)] // mutated only on Windows
        let mut env_allowlist = vec!["PATH".to_string()];
        #[cfg(windows)]
        for name in ["SystemRoot", "PATHEXT", "ComSpec", "TEMP", "TMP"] {
            env_allowlist.push(name.to_string());
        }
        EngineConfig {
            workers: 16,
            env_allowlist,
            global_budget: None,
            collect_grace: Duration::from_millis(400),
            required_isolation: IsolationTier::Tier0,
            install_signal_handlers: false,
        }
    }
}

/// A whole batch outcome, including engine-level accounting.
#[derive(Debug, Clone)]
pub struct BatchReport {
    pub results: Vec<ProbeResult>,
    /// Reader threads abandoned because a descendant held a pipe with no
    /// data (non-Unix path only; on Unix pipes are non-blocking and are
    /// simply closed, so this stays 0). Long-lived embedders should watch
    /// this: each leak is a thread + fd until the descendant exits.
    pub leaked_readers: usize,
    pub wall: Duration,
}

static LEAKED_READERS: AtomicUsize = AtomicUsize::new(0);
static CANCELLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Request cancellation of the running batch (same effect as SIGINT when
/// handlers are installed). Reset at the start of each `run_batch`.
pub fn request_cancellation() {
    CANCELLED.store(true, Ordering::Relaxed);
}

/// Run all probes, returning results in input order.
pub fn run_all(specs: &[ProbeSpec], config: &EngineConfig) -> Vec<ProbeResult> {
    run_batch(specs, config).results
}

/// Run all probes with engine-level accounting. Work is handed out through
/// a shared queue (dynamic scheduling), so a few slow probes do not strand
/// a whole static chunk while other workers idle.
pub fn run_batch(specs: &[ProbeSpec], config: &EngineConfig) -> BatchReport {
    let batch_start = Instant::now();
    CANCELLED.store(false, Ordering::Relaxed);
    #[cfg(unix)]
    if config.install_signal_handlers {
        unix_ffi::install_cancel_handlers();
    }
    let leaks_before = LEAKED_READERS.load(Ordering::Relaxed);
    let global_deadline = config.global_budget.map(|b| {
        batch_start
            .checked_add(b)
            .unwrap_or(batch_start + Duration::from_secs(86_400))
    });

    // Fail-closed isolation gate: refuse everything, spawn nothing.
    if config.required_isolation > supported_tier() {
        let results = specs
            .iter()
            .enumerate()
            .map(|(i, s)| ProbeResult {
                index: i,
                id: s.id.clone(),
                status: ProbeStatus::IsolationUnavailable {
                    required: config.required_isolation,
                    available: supported_tier(),
                },
                stdout: Vec::new(),
                stderr: Vec::new(),
                stdout_total: 0,
                stderr_total: 0,
                truncated: false,
                collect_abandoned: false,
                scratch_cleanup_failed: false,
                isolation: supported_tier(),
                duration: Duration::ZERO,
            })
            .collect();
        return BatchReport {
            results,
            leaked_readers: 0,
            wall: batch_start.elapsed(),
        };
    }

    if specs.is_empty() {
        return BatchReport {
            results: Vec::new(),
            leaked_readers: 0,
            wall: batch_start.elapsed(),
        };
    }
    let workers = config.workers.clamp(1, MAX_WORKERS).min(specs.len());

    let run = |i: usize| {
        // A panicking worker must not kill the batch or orphan siblings.
        match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            run_one(i, &specs[i], config, global_deadline)
        })) {
            Ok(r) => r,
            Err(_) => ProbeResult {
                index: i,
                id: specs[i].id.clone(),
                status: ProbeStatus::SpawnError("worker panicked".to_string()),
                stdout: Vec::new(),
                stderr: Vec::new(),
                stdout_total: 0,
                stderr_total: 0,
                truncated: false,
                collect_abandoned: false,
                scratch_cleanup_failed: false,
                isolation: supported_tier(),
                duration: Duration::ZERO,
            },
        }
    };
    let mut results: Vec<ProbeResult> = if workers == 1 {
        (0..specs.len()).map(run).collect()
    } else {
        let (job_tx, job_rx) = mpsc::channel::<usize>();
        let job_rx = Arc::new(Mutex::new(job_rx));
        let (res_tx, res_rx) = mpsc::channel::<ProbeResult>();
        std::thread::scope(|scope| {
            for _ in 0..workers {
                let job_rx = Arc::clone(&job_rx);
                let res_tx = res_tx.clone();
                scope.spawn(move || loop {
                    let index = {
                        // Poisoned lock: queue is unusable; exit the worker
                        // rather than panic the batch. Remaining jobs are
                        // still drained by other workers; if all die, the
                        // collector below fills the gaps honestly.
                        let rx = match job_rx.lock() {
                            Ok(rx) => rx,
                            Err(_) => return,
                        };
                        rx.recv()
                    };
                    match index {
                        Ok(i) => {
                            let r = run(i);
                            if res_tx.send(r).is_err() {
                                return;
                            }
                        }
                        Err(_) => return,
                    }
                });
            }
            for i in 0..specs.len() {
                let _ = job_tx.send(i);
            }
            drop(job_tx);
            drop(res_tx);
            res_rx.into_iter().collect()
        })
    };

    // Honest completeness: never silently return fewer results than specs.
    if results.len() < specs.len() {
        let seen: std::collections::HashSet<usize> = results.iter().map(|r| r.index).collect();
        for (i, s) in specs.iter().enumerate() {
            if !seen.contains(&i) {
                results.push(ProbeResult {
                    index: i,
                    id: s.id.clone(),
                    status: ProbeStatus::SpawnError(
                        "worker lost before running this probe".to_string(),
                    ),
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                    stdout_total: 0,
                    stderr_total: 0,
                    truncated: false,
                    collect_abandoned: false,
                    scratch_cleanup_failed: false,
                    isolation: supported_tier(),
                    duration: Duration::ZERO,
                });
            }
        }
    }
    results.sort_by_key(|r| r.index);
    BatchReport {
        results,
        leaked_readers: LEAKED_READERS
            .load(Ordering::Relaxed)
            .saturating_sub(leaks_before),
        wall: batch_start.elapsed(),
    }
}

/// The deterministic log for a whole run (input order, one line per probe).
pub fn deterministic_log(results: &[ProbeResult]) -> String {
    let mut out = String::new();
    for r in results {
        out.push_str(&r.log_line());
        out.push('\n');
    }
    out
}

fn blank_result(
    index: usize,
    spec: &ProbeSpec,
    status: ProbeStatus,
    start: Instant,
) -> ProbeResult {
    ProbeResult {
        index,
        id: spec.id.clone(),
        status,
        stdout: Vec::new(),
        stderr: Vec::new(),
        stdout_total: 0,
        stderr_total: 0,
        truncated: false,
        collect_abandoned: false,
        scratch_cleanup_failed: false,
        isolation: supported_tier(),
        duration: start.elapsed(),
    }
}

fn run_one(
    index: usize,
    spec: &ProbeSpec,
    config: &EngineConfig,
    global_deadline: Option<Instant>,
) -> ProbeResult {
    let start = Instant::now();
    if spec.program.as_os_str().is_empty() {
        return blank_result(
            index,
            spec,
            ProbeStatus::InvalidSpec("program is empty".to_string()),
            start,
        );
    }
    if spec.timeout > Duration::from_secs(86_400) {
        return blank_result(
            index,
            spec,
            ProbeStatus::InvalidSpec("timeout exceeds 24h cap".to_string()),
            start,
        );
    }
    for (k, v) in &spec.env {
        if k.is_empty() || k.contains('=') || k.contains('\0') || v.contains('\0') {
            return blank_result(
                index,
                spec,
                ProbeStatus::InvalidSpec(format!("invalid env entry {k:?}")),
                start,
            );
        }
    }
    if spec.timeout.is_zero() {
        return blank_result(
            index,
            spec,
            ProbeStatus::InvalidSpec("timeout is zero".to_string()),
            start,
        );
    }
    if CANCELLED.load(Ordering::Relaxed) {
        return blank_result(index, spec, ProbeStatus::Cancelled, start);
    }
    // Queue wait counts against the global budget: never spawn on an
    // exhausted budget "just to try".
    if let Some(d) = global_deadline {
        if Instant::now() >= d {
            return blank_result(index, spec, ProbeStatus::BudgetExhausted, start);
        }
    }

    // Scratch cwd (exclusive create; failure refuses the spawn).
    let mut scratch: Option<PathBuf> = None;
    let cwd_path: Option<PathBuf> = match &spec.cwd {
        CwdPolicy::Inherit => None,
        CwdPolicy::Path(p) => Some(p.clone()),
        CwdPolicy::Scratch => match make_scratch() {
            Ok(p) => {
                scratch = Some(p.clone());
                Some(p)
            }
            Err(e) => {
                return blank_result(
                    index,
                    spec,
                    ProbeStatus::SpawnError(format!("scratch cwd: {e}")),
                    start,
                )
            }
        },
    };

    let mut cmd = Command::new(&spec.program);
    cmd.args(&spec.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_clear();
    for name in &config.env_allowlist {
        if let Some(v) = std::env::var_os(name) {
            cmd.env(name, v);
        }
    }
    if let Some(dir) = &scratch {
        cmd.env("TMPDIR", dir).env("TEMP", dir).env("TMP", dir);
    }
    for (k, v) in &spec.env {
        cmd.env(k, v);
    }
    if let Some(cwd) = &cwd_path {
        cmd.current_dir(cwd);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // Own process group (pgid == pid), killable as a tree. Safe std API.
        cmd.process_group(0);
    }

    let mut child: Child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => {
            let mut r = blank_result(index, spec, ProbeStatus::SpawnError(e.to_string()), start);
            r.scratch_cleanup_failed = cleanup_scratch(scratch.as_deref());
            return r;
        }
    };
    let child_pid = child.id();

    let mut drain = Drain::new(&mut child, spec.max_output_bytes);
    let probe_deadline = start
        .checked_add(spec.timeout)
        .unwrap_or(start + Duration::from_secs(86_400));
    let effective_deadline = match global_deadline {
        Some(g) if g < probe_deadline => g,
        _ => probe_deadline,
    };
    let global_is_binding = matches!(global_deadline, Some(g) if g <= probe_deadline);

    // Main loop: drain both streams concurrently, watch exit + deadlines +
    // flood budget. No wait-then-read path exists.
    let mut kill_reason: Option<ProbeStatus> = None;
    let exit_status = loop {
        let had_data = drain.poll();
        if drain.discarded_exceeds(spec.max_discarded_bytes) {
            kill_reason = Some(ProbeStatus::OutputLimit);
            break None;
        }
        match child.try_wait() {
            Ok(Some(es)) => break Some(es),
            Ok(None) => {
                if CANCELLED.load(Ordering::Relaxed) {
                    kill_reason = Some(ProbeStatus::Cancelled);
                    break None;
                }
                if Instant::now() >= effective_deadline {
                    kill_reason = Some(if global_is_binding {
                        ProbeStatus::BudgetExhausted
                    } else {
                        ProbeStatus::Timeout
                    });
                    break None;
                }
                if !had_data {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
            Err(e) => {
                kill_reason = Some(ProbeStatus::SpawnError(format!("wait failed: {e}")));
                break None;
            }
        }
    };

    let status = if let Some(reason) = kill_reason {
        // Terminate BEFORE reaping: freeze the group so nothing can fork
        // during the kill, then SIGKILL the group, then reap the leader.
        // After reaping we never signal the pgid again (reuse safety).
        terminate(&mut child, child_pid);
        let _ = child.wait();
        reason
    } else {
        let es = exit_status.expect("exit status when not killed");
        if es.success() {
            ProbeStatus::Ok
        } else {
            ProbeStatus::NonZero(es.code())
        }
    };

    // Bounded collect: drain until EOF on both streams or grace expiry.
    // A descendant holding a pipe cannot hang the engine.
    let collect_deadline = Instant::now()
        .checked_add(config.collect_grace.min(Duration::from_secs(60)))
        .unwrap_or_else(Instant::now);
    while !drain.both_eof() {
        let had_data = drain.poll();
        if drain.both_eof() {
            break;
        }
        if Instant::now() >= collect_deadline {
            break;
        }
        if !had_data {
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    let collect_abandoned = !drain.both_eof();
    let (stdout, stdout_total, stderr, stderr_total) = drain.finish(collect_abandoned);
    let truncated = stdout_total as usize > stdout.len() || stderr_total as usize > stderr.len();
    let scratch_cleanup_failed = cleanup_scratch(scratch.as_deref());

    ProbeResult {
        index,
        id: spec.id.clone(),
        status,
        stdout,
        stderr,
        stdout_total,
        stderr_total,
        truncated,
        collect_abandoned,
        scratch_cleanup_failed,
        isolation: supported_tier(),
        duration: start.elapsed(),
    }
}

/// Terminate a running probe: Unix = SIGSTOP group, SIGKILL group;
/// elsewhere = kill the leader only (documented weaker: grandchildren may
/// survive on Windows in Tier 0).
fn terminate(child: &mut Child, child_pid: u32) {
    #[cfg(unix)]
    {
        if unix_ffi::signal_group(child_pid, unix_ffi::SIGSTOP) {
            let _ = unix_ffi::signal_group(child_pid, unix_ffi::SIGKILL);
            return;
        }
    }
    let _ = child_pid;
    let _ = child.kill();
}

static SCRATCH_COUNTER: AtomicUsize = AtomicUsize::new(0);

fn make_scratch() -> std::io::Result<PathBuf> {
    let base = std::env::temp_dir();
    for _ in 0..16 {
        let n = SCRATCH_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = base.join(format!(
            "probevet-scratch-{}-{n}-{nanos:x}",
            std::process::id()
        ));
        match std::fs::create_dir(&dir) {
            Ok(()) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    let _ = std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700));
                }
                return Ok(dir);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::AlreadyExists,
        "could not create a unique scratch directory",
    ))
}

/// Returns true if cleanup failed. Refuses to follow a swapped symlink:
/// if the path is no longer a plain directory, it is left alone and the
/// failure is reported instead of deleting through the link.
fn cleanup_scratch(dir: Option<&std::path::Path>) -> bool {
    let Some(dir) = dir else { return false };
    match std::fs::symlink_metadata(dir) {
        Ok(md) if md.file_type().is_dir() => std::fs::remove_dir_all(dir).is_err(),
        Ok(_) => true,   // replaced by something else: do not follow
        Err(_) => false, // already gone
    }
}

// ---------------------------------------------------------------------------
// Pipe draining.
//
// Unix: pipes are set O_NONBLOCK and drained by the worker thread itself,
// so abandoning collection just closes the read ends — no leaked threads.
// Non-Unix: one reader thread per stream feeding a channel; abandoning
// collection may leak a reader blocked on a silent pipe (counted in
// BatchReport::leaked_readers).
// ---------------------------------------------------------------------------

#[derive(Default)]
struct StreamState {
    kept: Vec<u8>,
    total: u64,
    eof: bool,
}

impl StreamState {
    fn push(&mut self, chunk: &[u8], cap: usize) {
        self.total += chunk.len() as u64;
        if self.kept.len() < cap {
            let take = (cap - self.kept.len()).min(chunk.len());
            self.kept.extend_from_slice(&chunk[..take]);
        }
    }
    fn discarded(&self) -> u64 {
        self.total.saturating_sub(self.kept.len() as u64)
    }
}

struct Drain {
    cap: usize,
    out: StreamState,
    err: StreamState,
    #[cfg(unix)]
    out_pipe: Option<std::process::ChildStdout>,
    #[cfg(unix)]
    err_pipe: Option<std::process::ChildStderr>,
    #[cfg(not(unix))]
    rx: mpsc::Receiver<(bool, Option<Vec<u8>>)>,
    #[cfg(not(unix))]
    readers_alive: usize,
}

impl Drain {
    fn new(child: &mut Child, cap: usize) -> Self {
        #[cfg(unix)]
        {
            let out_pipe = child.stdout.take();
            let err_pipe = child.stderr.take();
            if let Some(p) = &out_pipe {
                unix_ffi::set_nonblocking(p);
            }
            if let Some(p) = &err_pipe {
                unix_ffi::set_nonblocking(p);
            }
            Drain {
                cap,
                out: StreamState::default(),
                err: StreamState::default(),
                out_pipe,
                err_pipe,
                #[cfg(not(unix))]
                rx: mpsc::channel().1,
                #[cfg(not(unix))]
                readers_alive: 0,
            }
        }
        #[cfg(not(unix))]
        {
            let (tx, rx) = mpsc::channel::<(bool, Option<Vec<u8>>)>();
            let mut readers_alive = 0;
            if let Some(mut pipe) = child.stdout.take() {
                readers_alive += 1;
                let tx = tx.clone();
                std::thread::spawn(move || loop {
                    let mut buf = [0u8; 8192];
                    match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => {
                            let _ = tx.send((true, None));
                            break;
                        }
                        Ok(n) => {
                            if tx.send((true, Some(buf[..n].to_vec()))).is_err() {
                                break;
                            }
                        }
                    }
                });
            }
            if let Some(mut pipe) = child.stderr.take() {
                readers_alive += 1;
                let tx = tx.clone();
                std::thread::spawn(move || loop {
                    let mut buf = [0u8; 8192];
                    match pipe.read(&mut buf) {
                        Ok(0) | Err(_) => {
                            let _ = tx.send((false, None));
                            break;
                        }
                        Ok(n) => {
                            if tx.send((false, Some(buf[..n].to_vec()))).is_err() {
                                break;
                            }
                        }
                    }
                });
            }
            Drain {
                cap,
                out: StreamState::default(),
                err: StreamState::default(),
                rx,
                readers_alive,
            }
        }
    }

    /// Drain whatever is available right now. Returns true if any data/EOF.
    fn poll(&mut self) -> bool {
        let mut any = false;
        #[cfg(unix)]
        {
            if !self.out.eof {
                if let Some(p) = &mut self.out_pipe {
                    any |= drain_pipe(p, &mut self.out, self.cap);
                } else {
                    self.out.eof = true;
                }
            }
            if !self.err.eof {
                if let Some(p) = &mut self.err_pipe {
                    any |= drain_pipe(p, &mut self.err, self.cap);
                } else {
                    self.err.eof = true;
                }
            }
        }
        #[cfg(not(unix))]
        {
            // Bounded per poll, same flood-starvation reason as Unix.
            for _ in 0..128 {
                match self.rx.try_recv() {
                    Ok((is_out, Some(chunk))) => {
                        any = true;
                        if is_out {
                            self.out.push(&chunk, self.cap);
                        } else {
                            self.err.push(&chunk, self.cap);
                        }
                    }
                    Ok((is_out, None)) => {
                        any = true;
                        if is_out {
                            self.out.eof = true;
                        } else {
                            self.err.eof = true;
                        }
                    }
                    Err(_) => break,
                }
            }
        }
        any
    }

    fn both_eof(&self) -> bool {
        self.out.eof && self.err.eof
    }

    fn discarded_exceeds(&self, budget: u64) -> bool {
        self.out.discarded() > budget || self.err.discarded() > budget
    }

    fn finish(mut self, abandoned: bool) -> (Vec<u8>, u64, Vec<u8>, u64) {
        // One last non-blocking sweep so output written just before exit
        // is not lost to a race with the collect deadline.
        let _ = self.poll();
        #[cfg(not(unix))]
        if abandoned {
            // Readers still blocked on silent pipes are leaks; count them.
            let alive = (!self.out.eof as usize) + (!self.err.eof as usize);
            LEAKED_READERS.fetch_add(alive.min(self.readers_alive), Ordering::Relaxed);
        }
        let _ = abandoned;
        (
            std::mem::take(&mut self.out.kept),
            self.out.total,
            std::mem::take(&mut self.err.kept),
            self.err.total,
        )
    }
}

#[cfg(unix)]
fn drain_pipe<R: Read>(pipe: &mut R, state: &mut StreamState, cap: usize) -> bool {
    let mut any = false;
    let mut buf = [0u8; 8192];
    // Bound one poll's work (1 MiB) so a continuous flood cannot starve
    // the deadline/flood-budget checks in the caller loop.
    let mut budget = 1024 * 1024usize;
    loop {
        match pipe.read(&mut buf) {
            Ok(0) => {
                state.eof = true;
                return true;
            }
            Ok(n) => {
                any = true;
                state.push(&buf[..n], cap);
                budget = budget.saturating_sub(n);
                if budget == 0 || n < buf.len() {
                    return any;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => return any,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => {
                state.eof = true;
                return true;
            }
        }
    }
}

/// The crate's only unsafe code: three libc calls, no external dependency.
/// `kill` with a validated pgid, `getpgrp` for the self-protection check,
/// `fcntl` to set O_NONBLOCK on our own pipe read ends.
#[cfg(unix)]
#[allow(unsafe_code)]
mod unix_ffi {
    use std::os::unix::io::AsRawFd;

    #[cfg(target_os = "macos")]
    pub const SIGSTOP: i32 = 17;
    #[cfg(not(target_os = "macos"))]
    pub const SIGSTOP: i32 = 19;
    pub const SIGKILL: i32 = 9;

    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn getpgrp() -> i32;
        fn fcntl(fd: i32, cmd: i32, ...) -> i32;
        fn signal(sig: i32, handler: usize) -> usize;
        fn _exit(code: i32) -> !;
    }

    const SIGINT: i32 = 2;
    const SIGTERM: i32 = 15;

    extern "C" fn on_cancel_signal(_sig: i32) {
        // Async-signal-safe: one atomic store. Second signal: exit now.
        if super::CANCELLED.swap(true, std::sync::atomic::Ordering::Relaxed) {
            // SAFETY: _exit is async-signal-safe.
            unsafe { _exit(130) }
        }
    }

    pub fn install_cancel_handlers() {
        // SAFETY: handler only stores to an atomic (or _exit on repeat).
        unsafe {
            signal(SIGINT, on_cancel_signal as *const () as usize);
            signal(SIGTERM, on_cancel_signal as *const () as usize);
        }
    }

    /// Signal a whole process group. Refuses pgid <= 1 and our own group:
    /// a `kill(0)`/`kill(-1)` broadcast must be unreachable from here.
    pub fn signal_group(pgid: u32, sig: i32) -> bool {
        let pgid = pgid as i32;
        if pgid <= 1 {
            return false;
        }
        // SAFETY: getpgrp takes no arguments and cannot fail meaningfully.
        let own = unsafe { getpgrp() };
        if pgid == own || pgid == std::process::id() as i32 {
            return false;
        }
        // SAFETY: negative pid targets the process group; pgid validated
        // above (>1, not our own group, leader not yet reaped by caller).
        unsafe { kill(-pgid, sig) == 0 }
    }

    pub fn set_nonblocking<F: AsRawFd>(f: &F) {
        const F_GETFL: i32 = 3;
        const F_SETFL: i32 = 4;
        #[cfg(target_os = "macos")]
        const O_NONBLOCK: i32 = 0x0004;
        #[cfg(not(target_os = "macos"))]
        const O_NONBLOCK: i32 = 0o4000;
        let fd = f.as_raw_fd();
        // SAFETY: fd is our own pipe read end, alive for the call.
        unsafe {
            let flags = fcntl(fd, F_GETFL);
            if flags >= 0 {
                let _ = fcntl(fd, F_SETFL, flags | O_NONBLOCK);
            }
        }
    }
}

fn sanitize(id: &str) -> String {
    // Strip terminal control sequences (ESC is a control char) and newlines
    // so a hostile id cannot inject into logs/reports.
    id.chars()
        .map(|c| if c.is_control() { '?' } else { c })
        .collect()
}

fn fnv1a(data: &[u8]) -> u64 {
    fnv1a_continue(0xcbf2_9ce4_8422_2325, data)
}

fn fnv1a_continue(mut h: u64, data: &[u8]) -> u64 {
    for &b in data {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fnv1a_known_vectors() {
        assert_eq!(fnv1a(b""), 0xcbf2_9ce4_8422_2325);
        assert_eq!(fnv1a(b"a"), 0xaf63_dc4c_8601_ec8c);
        assert_eq!(fnv1a(b"foobar"), 0x8594_4171_f739_67e8);
    }

    #[test]
    fn log_line_has_no_timing_and_sanitizes() {
        let mut r = ProbeResult {
            index: 3,
            id: "cli-003\u{1b}[31m --help".into(),
            status: ProbeStatus::Ok,
            stdout: b"hi".to_vec(),
            stderr: Vec::new(),
            stdout_total: 2,
            stderr_total: 0,
            truncated: false,
            collect_abandoned: false,
            scratch_cleanup_failed: false,
            isolation: IsolationTier::Tier0,
            duration: Duration::from_millis(42),
        };
        let a = r.log_line();
        r.duration = Duration::from_secs(9);
        assert_eq!(a, r.log_line());
        assert!(a.starts_with("0003 cli-003?[31m --help status=ok"));
        assert!(!a.contains('\u{1b}'));
    }

    #[test]
    fn tier_ordering_and_labels() {
        assert!(IsolationTier::Tier0 < IsolationTier::Tier1);
        assert_eq!(IsolationTier::from_u8(2), Some(IsolationTier::Tier2));
        assert_eq!(IsolationTier::from_u8(9), None);
        assert_eq!(supported_tier(), IsolationTier::Tier0);
    }
}
