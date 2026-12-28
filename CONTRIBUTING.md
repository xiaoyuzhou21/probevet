# Contributing

Issues and PRs welcome. Ground rules that keep probevet honest:

- Zero dependencies. New capability that needs a crate needs a design
  discussion first; the Unix FFI shim stays the only unsafe code.
- No silent downgrade: anything that weakens a bound (timeout, caps,
  collect, budget, isolation tier) must surface in results/docs, or not ship.
- Every bound needs an adversarial test (hang, flood, pipe-holding or
  setsid descendant, budget exhaustion) asserting bounded return + honest
  classification — not just the happy path.
- Claims need measurements with method + machine/load noted (see BENCH.md);
  paired medians over absolutes on shared machines.
- UI strings are bilingual: Chinese default, English via `--lang en`.
  README.md (English) and README.zh-CN.md change together.

Run before submitting: `cargo fmt --check && cargo clippy --all-targets -- -D warnings && cargo test`
