//! Engine behaviour tests. Unix-only scenarios are cfg-gated; the portable
//! ones run everywhere (CI covers Linux/macOS/Windows).
#![cfg(unix)]

use probevet::{
    deterministic_log, run_all, run_batch, CwdPolicy, EngineConfig, IsolationTier, ProbeSpec,
    ProbeStatus,
};
use std::time::{Duration, Instant};

fn sh(id: &str, script: &str) -> ProbeSpec {
    ProbeSpec::new(id, "/bin/sh", &["-c", script])
}

fn cfg(workers: usize) -> EngineConfig {
    EngineConfig {
        workers,
        ..Default::default()
    }
}

#[test]
fn parallel_results_in_input_order_and_log_deterministic() {
    let specs: Vec<ProbeSpec> = (0..12)
        .map(|i| {
            sh(
                &format!("p{i}"),
                &format!("sleep 0.0{}; echo out-{i}", 12 - i),
            )
        })
        .collect();
    let serial = run_all(&specs, &cfg(1));
    let parallel = run_all(&specs, &cfg(8));
    for (i, r) in parallel.iter().enumerate() {
        assert_eq!(r.index, i);
        assert_eq!(r.status, ProbeStatus::Ok);
        assert_eq!(
            String::from_utf8_lossy(&r.stdout).trim(),
            format!("out-{i}")
        );
    }
    assert_eq!(deterministic_log(&serial), deterministic_log(&parallel));
}

#[test]
fn timeout_kills_probe_and_its_children() {
    let marker = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("probevet-marker-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let mut spec = sh(
        "hang",
        &format!("(sleep 0.6; touch {}) & sleep 30", marker.display()),
    );
    spec.timeout = Duration::from_millis(200);
    let t = Instant::now();
    let results = run_all(&[spec], &cfg(1));
    assert_eq!(results[0].status, ProbeStatus::Timeout);
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "timeout took {:?}",
        t.elapsed()
    );
    std::thread::sleep(Duration::from_millis(900));
    assert!(!marker.exists(), "grandchild survived timeout kill");
}

/// Audit red line: leader exits fast, grandchild holds stdout open.
/// The engine must return within the collect grace with partial output,
/// not wait for EOF (the prototype hung here).
#[test]
fn grandchild_holding_pipe_does_not_hang_engine() {
    let mut spec = sh("pipe-holder", "echo early; (sleep 5; echo late) & exit 0");
    spec.timeout = Duration::from_secs(10);
    let mut config = cfg(1);
    config.collect_grace = Duration::from_millis(300);
    let t = Instant::now();
    let results = run_all(&[spec], &config);
    let elapsed = t.elapsed();
    assert_eq!(results[0].status, ProbeStatus::Ok);
    assert!(results[0].collect_abandoned, "must flag abandoned collect");
    assert!(String::from_utf8_lossy(&results[0].stdout).contains("early"));
    assert!(
        elapsed < Duration::from_secs(3),
        "bounded collect failed, took {elapsed:?}"
    );
}

/// setsid escapee holding the pipe: liveness guaranteed, containment is
/// explicitly not (Tier0). Engine returns bounded and flags it.
#[cfg(target_os = "linux")]
#[test]
fn setsid_grandchild_holding_pipe_returns_bounded() {
    let mut spec = sh(
        "setsid-holder",
        "echo early; setsid sh -c 'sleep 5; echo late' & exit 0",
    );
    spec.timeout = Duration::from_secs(10);
    let mut config = cfg(1);
    config.collect_grace = Duration::from_millis(300);
    let t = Instant::now();
    let report = run_batch(&[spec], &config);
    assert_eq!(report.results[0].status, ProbeStatus::Ok);
    assert!(report.results[0].collect_abandoned);
    assert!(
        t.elapsed() < Duration::from_secs(3),
        "took {:?}",
        t.elapsed()
    );
    assert_eq!(
        report.leaked_readers, 0,
        "unix non-blocking pipes must not leak readers"
    );
}

/// Fast CLI / hanging CLI mixed batch: hangs are timeout-capped and do not
/// serialize the fast ones; logs identical serial vs parallel.
#[test]
fn fast_and_hang_mixed_batch() {
    let mut specs: Vec<ProbeSpec> = (0..20)
        .map(|i| sh(&format!("fast-{i}"), &format!("echo fast-{i}")))
        .collect();
    for i in 0..4 {
        let mut s = sh(&format!("hang-{i}"), "sleep 30");
        s.timeout = Duration::from_millis(250);
        specs.push(s);
    }
    let t = Instant::now();
    let parallel = run_all(&specs, &cfg(8));
    let elapsed = t.elapsed();
    assert!(
        elapsed < Duration::from_secs(4),
        "mixed batch took {elapsed:?}"
    );
    assert_eq!(
        parallel
            .iter()
            .filter(|r| r.status == ProbeStatus::Timeout)
            .count(),
        4
    );
    assert_eq!(
        parallel
            .iter()
            .filter(|r| r.status == ProbeStatus::Ok)
            .count(),
        20
    );
    let serial = run_all(&specs, &cfg(1));
    assert_eq!(deterministic_log(&serial), deterministic_log(&parallel));
}

#[test]
fn output_cap_truncates_but_drains() {
    let mut spec = sh(
        "spam",
        "i=0; while [ $i -lt 5000 ]; do echo 0123456789; i=$((i+1)); done",
    );
    spec.max_output_bytes = 1024;
    spec.timeout = Duration::from_secs(10);
    let results = run_all(&[spec], &cfg(1));
    let r = &results[0];
    assert_eq!(
        r.status,
        ProbeStatus::Ok,
        "spam probe must not deadlock or be killed"
    );
    assert_eq!(r.stdout.len(), 1024);
    assert_eq!(r.stdout_total, 5000 * 11);
    assert!(r.truncated);
}

/// Flood past the discard budget terminates as OutputLimit (not Timeout),
/// bounding reader CPU.
#[test]
fn flood_past_discard_budget_is_output_limit() {
    let mut spec = sh(
        "flood",
        "while :; do echo 012345678901234567890123456789; done",
    );
    spec.max_output_bytes = 1024;
    spec.max_discarded_bytes = 64 * 1024;
    spec.timeout = Duration::from_secs(30);
    let t = Instant::now();
    let results = run_all(&[spec], &cfg(1));
    assert_eq!(results[0].status, ProbeStatus::OutputLimit);
    assert!(
        t.elapsed() < Duration::from_secs(5),
        "flood kill took {:?}",
        t.elapsed()
    );
    assert_eq!(results[0].stdout.len(), 1024);
}

#[test]
fn env_is_cleared_except_allowlist_and_explicit() {
    std::env::set_var("PROBEVET_SECRET", "should-not-leak");
    let mut spec = sh(
        "env",
        "echo \"secret=[$PROBEVET_SECRET] given=[$GIVEN] path_set=${PATH:+yes}\"",
    );
    spec.env = vec![("GIVEN".to_string(), "yes".to_string())];
    let results = run_all(&[spec], &cfg(1));
    let out = String::from_utf8_lossy(&results[0].stdout).into_owned();
    assert!(out.contains("secret=[]"), "env leaked: {out}");
    assert!(out.contains("given=[yes]"), "explicit env missing: {out}");
    assert!(
        out.contains("path_set=yes"),
        "PATH allowlist missing: {out}"
    );
    std::env::remove_var("PROBEVET_SECRET");
}

#[test]
fn nonzero_and_spawn_error_are_reported_not_panicked() {
    let specs = vec![
        sh("fail", "echo oops >&2; exit 3"),
        ProbeSpec::new("missing", "/nonexistent/definitely-not-a-cli", &["--help"]),
    ];
    let results = run_all(&specs, &cfg(2));
    assert_eq!(results[0].status, ProbeStatus::NonZero(Some(3)));
    assert!(matches!(results[1].status, ProbeStatus::SpawnError(_)));
}

/// Fail-closed: requiring Tier1 spawns nothing at all.
#[test]
fn required_tier_above_supported_refuses_to_spawn() {
    let marker = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join(format!("probevet-tier-marker-{}", std::process::id()));
    let _ = std::fs::remove_file(&marker);
    let spec = sh("must-not-run", &format!("touch {}", marker.display()));
    let mut config = cfg(1);
    config.required_isolation = IsolationTier::Tier1;
    let results = run_all(&[spec], &config);
    assert!(matches!(
        results[0].status,
        ProbeStatus::IsolationUnavailable {
            required: IsolationTier::Tier1,
            available: IsolationTier::Tier0
        }
    ));
    assert!(!marker.exists(), "probe ran despite isolation refusal");
}

/// Global budget: queued probes past the deadline never spawn.
#[test]
fn global_budget_stops_queue_and_running() {
    let mut specs: Vec<ProbeSpec> = (0..6)
        .map(|i| {
            let mut s = sh(&format!("slow-{i}"), "sleep 5; echo done");
            s.timeout = Duration::from_secs(10);
            s
        })
        .collect();
    specs[0].timeout = Duration::from_secs(10);
    let mut config = cfg(2);
    config.global_budget = Some(Duration::from_millis(400));
    let t = Instant::now();
    let results = run_all(&specs, &config);
    assert!(
        t.elapsed() < Duration::from_secs(3),
        "budget batch took {:?}",
        t.elapsed()
    );
    assert!(
        results
            .iter()
            .all(|r| r.status == ProbeStatus::BudgetExhausted),
        "statuses: {:?}",
        results.iter().map(|r| r.status.label()).collect::<Vec<_>>()
    );
}

#[test]
fn workers_are_clamped_and_invalid_specs_rejected() {
    let specs = vec![
        sh("a", "echo a"),
        ProbeSpec::new("empty-program", "", &[]),
        {
            let mut s = sh("zero-timeout", "echo x");
            s.timeout = Duration::ZERO;
            s
        },
    ];
    let results = run_all(&specs, &cfg(100_000));
    assert_eq!(results.len(), 3);
    assert_eq!(results[0].status, ProbeStatus::Ok);
    assert!(matches!(results[1].status, ProbeStatus::InvalidSpec(_)));
    assert!(matches!(results[2].status, ProbeStatus::InvalidSpec(_)));
}

#[test]
fn scratch_cwd_is_private_and_cleaned() {
    let mut spec = sh("scratch", "pwd; echo hi > made.txt; ls made.txt");
    spec.cwd = CwdPolicy::Scratch;
    let results = run_all(&[spec], &cfg(1));
    let r = &results[0];
    assert_eq!(
        r.status,
        ProbeStatus::Ok,
        "stderr: {}",
        String::from_utf8_lossy(&r.stderr)
    );
    assert!(!r.scratch_cleanup_failed);
    let out = String::from_utf8_lossy(&r.stdout).into_owned();
    let dir = out.lines().next().unwrap_or("").trim();
    assert!(
        dir.contains("probevet-scratch-"),
        "unexpected scratch dir: {dir}"
    );
    assert!(
        !std::path::Path::new(dir).exists(),
        "scratch dir left behind: {dir}"
    );
}

#[test]
fn hostile_spec_values_are_rejected_not_panicked() {
    let mut bad_env = sh("bad-env", "echo x");
    bad_env.env = vec![("A=B".to_string(), "v".to_string())];
    let mut huge_timeout = sh("huge", "echo x");
    huge_timeout.timeout = Duration::from_millis(u64::MAX);
    let results = run_all(&[bad_env, huge_timeout], &cfg(2));
    assert!(matches!(results[0].status, ProbeStatus::InvalidSpec(_)));
    assert!(matches!(results[1].status, ProbeStatus::InvalidSpec(_)));
}
