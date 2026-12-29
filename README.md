**🌐 Language / 语言：English | [简体中文](README.zh-CN.md)**

# probevet

> 🧭 **One entry point**: this tool is now collected under
> [guardvet](https://github.com/xiaoyuzhou21/guardvet) (`guardvet probe`; one
> binary + one MCP server + one routing Skill, with the full tool index and
> install guide).
> This repo stays and remains usable; maintenance is now a slower weekly pass —
> bug fixes and real-world reports still welcome. Main line:
> [pipefit](https://github.com/xiaoyuzhou21/pipefit) · Featured:
> [unpackvet](https://github.com/xiaoyuzhou21/unpackvet).

**Run external commands in parallel — with every bound that keeps them from hanging you.**

[![CI](https://img.shields.io/github/actions/workflow/status/xiaoyuzhou21/probevet/ci.yml?branch=main&label=CI)](https://github.com/xiaoyuzhou21/probevet/actions)
[![Release](https://img.shields.io/github/v/release/xiaoyuzhou21/probevet)](https://github.com/xiaoyuzhou21/probevet/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**~561 KiB · zero dependencies (std-only Rust) · CLI + library + MCP · Linux/macOS/Windows.**
Install: download a [Release binary](https://github.com/xiaoyuzhou21/probevet/releases), or
`git clone https://github.com/xiaoyuzhou21/probevet && cd probevet && cargo build --release`

`probevet` is a **bounded probe execution engine**: it runs many external
commands ("probes" — think `--help`/`--version` sweeps over hundreds of CLIs
in CI or agent tooling) through a bounded worker pool, where every axis that
can hang or exhaust the caller has a hard bound:

- **Timeout + process-group kill** — per-probe deadline; on Unix each probe
  gets its own process group, frozen (SIGSTOP) then killed (SIGKILL) before
  the leader is reaped, so ordinary descendants don't survive and the pgid is
  never signalled after reaping.
- **Output caps + flood budget** — per-stream kept-bytes cap, drained and
  counted past the cap; flooding past the discarded-bytes budget terminates
  the probe as `output-limit` instead of burning unbounded reader CPU.
- **Bounded collect** — if the leader exits but a descendant holds the pipes
  open, collection waits only a short grace, then returns partial output
  flagged `collect_abandoned`. The engine never waits for EOF forever.
- **Global budget** — a whole-batch deadline; queue wait counts, queued
  probes past it are never spawned.
- **No shell, env allowlist, stdin closed** — argv array exec, environment
  cleared except `PATH` (plus explicit variables), optional private scratch
  cwd (0700, exclusive create, cleaned up).
- **Deterministic log** — results in input order; the log line carries no
  timing data, so identical probe output gives a byte-identical log at any
  worker count. Diff it in CI.
- **Isolation tiers, fail-closed** — this build is **Tier 0** (bounded
  execution). Asking for Tier 1+ refuses to spawn anything and says so in
  every result. It never silently downgrades.

> **Not a sandbox.** Tier 0 has no filesystem, network, syscall, CPU, memory
> or process-count isolation. Probes run as your uid; a descendant that calls
> `setsid` escapes the group kill (the engine still returns on time, flagged —
> liveness, not containment). Don't run truly untrusted binaries expecting
> containment. Full model: [SECURITY.md](SECURITY.md).

```console
$ probevet run --timeout-ms 3000 -- git --version
$ probevet batch probes.jsonl --workers 16 --global-budget-ms 60000
$ probevet doctor
$ probevet mcp        # MCP stdio: probe_run / probe_batch / probe_doctor
```

Batch specs are JSONL, one probe per line:

```json
{"id":"git-help","program":"git","args":["--help"],"timeout_ms":3000,"cap_bytes":65536}
{"id":"rg-version","program":"rg","args":["--version"],"timeout_ms":3000,"scratch":true}
```

Output is the deterministic log (or `--json` per result):

```text
0000 git-help status=ok stdout=8192B stderr=0B truncated=true abandoned=false tier=tier0 fnv1a=…
```

## Measured

Same engine, `workers=1` vs `workers=16`, interleaved reps, median of 3,
fake CLIs sleeping a deterministic 10–30 ms (mean 20 ms) per probe,
shared 4-vCPU VM (load ≈2.7–4.5 during measurement; absolutes are noisy,
the paired ratio is the claim). Two full runs on 2026-12-28:

| Scenario | Serial median | Parallel (16w) median | Speedup |
| --- | --- | --- | --- |
| 50 CLIs × help+version (100 probes) | 2182–2245 ms | 152 ms | **14.3–14.8×** |
| 200 CLIs × help+version (400 probes) | 9039–9239 ms | 663–854 ms | **10.8–13.6×** |
| Mixed: 100 fast + 10 hanging (300 ms timeout) | 5269–5280 ms | 443–503 ms | **10.5–11.9×** |

Deterministic logs were byte-identical serial vs parallel in every rep, and
all 10 hanging probes were timeout-capped. Earlier prototype measurement
under heavy load (load ≈21) gave ~8×; the ratio depends on load and on how
wait-dominated your probes are — CPU-bound probes scale with cores, not
workers. Reproduce: `probevet bench --workers 16 --reps 3 --ns 50,200`.
Details and honesty notes: [BENCH.md](BENCH.md).

## Install (one-liner / let your AI do it / manual)

macOS / Linux (detects OS/arch, verifies SHA256, installs to `~/.local/bin`, no sudo):

```sh
curl -fsSL https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/install.sh | sh
```

Windows PowerShell:

```powershell
irm https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/install.ps1 | iex
```

> Wary of `curl | sh`? Reasonable: the scripts are short — read
> [install.sh](install.sh) first, or download manually from
> [Releases](https://github.com/xiaoyuzhou21/probevet/releases) and check
> `SHA256SUMS.txt`. Verify with `probevet --version`.

**Let your AI install it** — paste this one sentence to your AI agent:

> Install probevet for me: follow https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/llms.txt , then run `probevet --version` and `probevet doctor` to verify.

Or with Cargo: `cargo install probevet` ([crates.io](https://crates.io/crates/probevet)).

As a Rust library:

```toml
probevet = "0.1"
```

```rust
use probevet::{run_batch, EngineConfig, ProbeSpec};
use std::time::Duration;

let specs = vec![ProbeSpec::new("git-help", "git", &["--help"])];
let report = run_batch(&specs, &EngineConfig {
    workers: 16,
    global_budget: Some(Duration::from_secs(60)),
    ..Default::default()
});
assert!(report.results[0].status.is_ok());
```

## Interface language

Chinese by default; `--lang en` switches (anywhere on the command line),
and a locale that clearly says `en` (LC_ALL > LC_MESSAGES > LANG) selects
English automatically. `--lang zh` forces Chinese.

## Exit codes

`run`: child's exit code passes through; `124` timeout/budget exhausted,
`125` output-limit / isolation unavailable / invalid spec, `127` spawn error,
`130` cancelled by SIGINT/SIGTERM (in-flight probes are group-killed).
`batch`: `0` all ok, `1` any probe not ok, `2` usage/parse error (a bad spec
line fails the batch before anything runs).

## How it compares

Single-command wrappers (duct, subprocess, wait-timeout, command-seam) cover
"run one child with a timeout". OS sandboxes (bubblewrap, nsjail, Landlock
tools) cover real isolation on one platform. probevet's niche is the batch
layer between them: bounded parallel probing with a global budget,
deterministic cross-worker logs, flood/collect bounds, and isolation tiers
that fail closed instead of quietly weakening — cross-platform, zero
dependencies, embeddable as a library, CLI, or MCP server. If you need real
isolation, use a sandbox; probevet will tell you (Tier 1+) rather than
pretend.

## Desktop app (probe configure / run / display)

Run probes without a terminal: type one command or paste a JSONL
batch, set timeout / output cap / workers / global budget in the GUI,
and see per-probe results. Download from
[Releases](https://github.com/xiaoyuzhou21/probevet/releases)
(the `app-v*` release; verify against `SHA256SUMS.txt`):

| OS | Download | Install |
|---|---|---|
| macOS (Apple Silicon) | `probevet_*_aarch64.dmg` | Open the dmg, drag into Applications |
| macOS (Intel) | `probevet_*_x64.dmg` | Same |
| Windows | `probevet_*_x64-setup.exe` (or `.msi`) | Double-click |
| Linux (Debian/Ubuntu) | `probevet_*_amd64.deb` | `sudo apt install ./probevet_*.deb` |
| Linux (other) | `probevet_*_amd64.AppImage` | `chmod +x`, then run (prefer deb if you can) |

Unsigned (no certificate bought): on macOS right-click the app →
Open the first time; on Windows use SmartScreen "More info → Run
anyway". See [app/README.md](app/README.md).

Honest note: probevet still lives mainly in scripts, CI and agents,
and the CLI stays zero-dependency Tier 0. The desktop app is an
**optional** Tauri shell; execution is done by the same probevet CLI
bundled inside it (no shell, argv arrays only). It is still **not a
sandbox** — probes run as you. The earlier no-GUI assessment in
[docs/app-assessment.md](docs/app-assessment.md) still applies to the
attack surface: only run probes you configured yourself.

## License

MIT. Binaries are not code-signed: macOS may quarantine downloads
(`xattr -d com.apple.quarantine ./probevet`), Windows SmartScreen may warn.

## MCP Registry

- MCP Registry name: `mcp-name: io.github.xiaoyuzhou21/probevet`
- 作为 MCP 服务器运行 / Run as an MCP server (stdio): `probevet mcp`
