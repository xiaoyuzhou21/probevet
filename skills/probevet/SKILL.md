---
name: probevet
description: >-
  Run external commands with hard bounds (timeout, process-group kill,
  output caps, global budget, deterministic log) via the probevet CLI,
  library, or MCP server. Use when probing many CLIs in parallel
  (--help/--version sweeps), running semi-trusted commands that might hang
  or flood output, or when an agent/CI step needs bounded execution with
  honest status classification. Tier0 bounded execution only — not a
  sandbox; requiring higher isolation fails closed.
---

# probevet — bounded probe execution

`probevet` runs external commands through a bounded worker pool where every
axis that can hang the caller has a limit: per-probe timeout (Unix:
process-group SIGSTOP→SIGKILL), per-stream output cap plus flood budget,
bounded collect when a descendant holds the pipes, batch global budget,
env allowlist, stdin closed, no shell. Results come back in input order
with a deterministic log (no timing data) that is byte-identical across
worker counts for identical probe output.

## When to use

- Probing many installed CLIs (`--help`/`--version`) for an inventory,
  doctor check, or compatibility sweep.
- Running commands that might hang, flood stdout, or spawn grandchildren,
  where the caller must return on time no matter what.
- CI gates that diff probe results between runs (deterministic log).

Do **not** present it as a sandbox: no filesystem/network/syscall
isolation, probes run as the user's uid, `setsid` descendants can survive
(the engine returns on time and flags `collect_abandoned`). For untrusted
binaries use a real sandbox; `probevet run --require-tier 1 -- ...` will
refuse (exit 125) rather than pretend.

## Commands

```sh
probevet run [--timeout-ms N] [--cap BYTES] [--env K=V]... [--scratch] [--json] -- PROGRAM [ARGS...]
probevet batch specs.jsonl [--workers 16] [--global-budget-ms N] [--json]
probevet doctor [--json]
probevet mcp   # MCP stdio: probe_run / probe_batch / probe_doctor
```

Batch spec, one JSON per line:
`{"id":"git-help","program":"git","args":["--help"],"timeout_ms":3000,"cap_bytes":65536,"env":{},"scratch":false}`

Chinese interface by default; add `--lang en` for English.

If `probevet` is not on PATH, install per
https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/llms.txt
(one-liner scripts verify SHA256), or say plainly that it is not installed
instead of silently falling back to unbounded shell loops.

## Interpreting results

Statuses are mutually exclusive and honest: `ok`, `exit=N`, `signal`,
`timeout`, `output-limit`, `budget-exhausted`, `spawn-error`,
`invalid-spec`, `isolation-unavailable`. `truncated=true` means kept
output hit the cap (totals still counted); `collect_abandoned=true` means
a descendant held a pipe past the grace — output is partial and the
descendant may still be running. Report those flags; never present
partial output as complete.

Exit codes: `run` passes the child's code through (124 timeout/budget,
125 output-limit/isolation/invalid, 127 spawn error); `batch` is 0 only
if every probe is ok, 1 if any is not, 2 on usage/parse error (nothing
runs if a spec line is bad).

## Workflow

1. Build the probe list (program + argv arrays; never shell strings).
2. Set per-probe timeouts and a batch global budget; keep workers ≤ 16
   unless probes are long-waiting.
3. Run `batch --json` (or MCP `probe_batch`), branch on status per probe.
4. Summarise counts by status; call out timeouts, truncations and
   abandoned collects explicitly.
