# Changelog

## 0.1.0 — 2026-12-28

First release. Bounded probe execution engine (Tier 0), zero dependencies.

- Library: bounded worker pool (clamped 1..=64), per-probe timeout with
  Unix process-group freeze+kill before reap, per-stream output cap +
  discarded-bytes flood budget (`output-limit`), bounded collect for
  pipe-holding descendants (`collect_abandoned`), batch global budget
  (queue wait counts), env allowlist, stdin closed, private scratch cwd,
  deterministic input-order log, isolation tiers with fail-closed refusal
  above Tier 0, leaked-reader accounting on non-Unix.
- CLI: `run` / `batch` (JSONL specs) / `bench` / `doctor` / `mcp`
  (probe_run, probe_batch, probe_doctor). Chinese interface by default,
  `--lang zh|en`, locale followed when clearly zh/en.
- Adversarial tests: hanging probe with grandchildren, grandchild and
  setsid descendant holding pipes, fast/hang mixed batch, output flood,
  env leakage, global budget, isolation refusal spawning nothing,
  scratch cleanup, MCP round-trip.
- Measured (shared VM, paired medians): 14.3–14.8× at N=50, 10.8–13.6×
  at N=200, 10.5–11.9× mixed fast/hang, 16 workers vs serial. See BENCH.md.
