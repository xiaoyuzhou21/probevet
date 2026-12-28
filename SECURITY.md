# Security model / 安全模型

probevet is a **bounded probe execution engine**, not a sandbox.
probevet 是**有界探针执行引擎**，不是沙箱。

## Isolation tiers / 隔离分级

| Tier | Meaning | This build |
| --- | --- | --- |
| 0 | Bounded execution: timeout, process-group kill (Unix), output caps + flood budget, env allowlist, stdin closed, bounded collect, global budget | ✅ implemented |
| 1 | Resource limits (cgroup v2 / Windows Job Objects): process count, memory, CPU hard limits | ❌ not implemented |
| 2 | OS isolation (namespaces / Landlock / seccomp / AppContainer): filesystem & network confinement | ❌ not implemented |
| 3 | VM / microVM | ❌ not implemented |

Requiring a tier above the supported one (`--require-tier 1`, library
`required_isolation`, MCP `require_tier`) **refuses to spawn anything** and
reports `isolation-unavailable` in every result. There is no silent
downgrade path. `probevet doctor` reports the supported tier.

要求高于可提供等级时**拒绝启动任何进程**，每条结果报
`isolation-unavailable`，不存在静默降级。`probevet doctor` 可查当前等级。

## What Tier 0 does not protect against / Tier 0 不防什么

- **Filesystem / network**: probes run as your uid, can read/write any path
  you can, and use the network. Scratch cwd only avoids polluting the
  caller's directory; absolute paths still reach everything.
- **`setsid` escape**: a descendant that creates a new session leaves the
  process group and survives the group kill. The engine still returns on
  time (liveness) and flags `collect_abandoned` if it held a pipe, but the
  escapee may keep running and causing side effects (ports, locks, files).
  **Return ≠ cleaned up.**
- **Resource exhaustion inside the timeout**: fork bombs, memory bombs and
  disk filling are bounded in *time* only, not in count/bytes (that is
  Tier 1). Default concurrency (16, hard cap 64) bounds how many probes can
  do this at once, not what one probe can do.
- **Windows**: no process-group kill in Tier 0; only the direct child is
  killed on timeout, grandchildren may survive, and a reader thread can
  leak if a descendant holds a pipe silently (counted as `leaked_readers`
  in batch reports). macOS/Linux do not leak readers (non-blocking pipes).
- **Timing side channels / measurement pollution**: parallel probes contend
  for CPU; elapsed times under parallelism are not comparable to serial
  baselines. The deterministic log deliberately excludes timing.

## What Tier 0 does guarantee / Tier 0 保证什么

- Engine liveness: every probe returns within
  `min(timeout, remaining global budget) + collect_grace` plus kill/reap
  overhead, whatever the probe does (hang, flood, pipe-holding descendant).
- Bounded memory from output: at most `cap_bytes` kept per stream per
  in-flight probe; flooding past `discard_budget_bytes` terminates the probe.
- No shell injection surface: argv is exec'd as an array; the API has no
  shell-string entry point.
- Environment hygiene: cleared except an allowlist (`PATH` by default;
  Windows adds system essentials) plus explicit per-probe variables.
- Kill safety: pgid is validated (> 1, never our own group), the group is
  frozen (SIGSTOP) before SIGKILL to close the fork-during-kill race, and
  the pgid is never signalled after the leader is reaped (pgid-reuse safe).
- Cancellation: the CLI installs SIGINT/SIGTERM handlers; the first signal
  group-kills in-flight probes and refuses queued ones (`cancelled`,
  exit 130), a second exits immediately. Library embedders opt in via
  `install_signal_handlers` / `request_cancellation()`. (Windows: Ctrl-C
  terminates the engine; Tier 0 cannot group-kill there.)
- Memory accounting: in-flight kept output is bounded by
  `workers × 2 streams × cap`; *retained results* additionally scale with
  the number of specs the caller passes (the CLI reads the whole spec file;
  MCP caps a call at 1000 probes).
- Honest classification: `ok / exit=N / signal / timeout / output-limit /
  budget-exhausted / spawn-error / invalid-spec / isolation-unavailable`
  are mutually exclusive; truncation and abandoned collection are explicit
  flags, never folded into the data.
- Log safety: probe ids are sanitized of control characters (including ESC)
  before entering the deterministic log; probe output is returned as bytes
  (JSON modes use lossy UTF-8) and is never interpreted by the engine.

## Unsafe code

Zero dependencies. `#![deny(unsafe_code)]` crate-wide except one audited
Unix FFI shim (`kill`, `getpgrp`, `fcntl(O_NONBLOCK)`) in `src/lib.rs`;
process-group creation uses the safe `CommandExt::process_group`.

## Reporting

Please open a GitHub issue for security-relevant bugs (hangs, escapes from
the stated bounds, false success). Do not include secrets in reports.
