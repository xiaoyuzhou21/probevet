//! CLI surface tests (portable; uses the built binary itself as probe).
use std::io::Write;
use std::process::{Command, Stdio};

fn bin() -> &'static str {
    env!("CARGO_BIN_EXE_probevet")
}

fn run(args: &[&str]) -> (i32, String, String) {
    let out = Command::new(bin())
        .args(args)
        .output()
        .expect("spawn probevet");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn version_and_bilingual_help() {
    let (code, out, _) = run(&["--version"]);
    assert_eq!(code, 0);
    assert!(out.starts_with("probevet "), "{out}");
    let (code, out, _) = run(&["--lang", "zh", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("用法"), "{out}");
    let (code, out, _) = run(&["--lang", "en", "--help"]);
    assert_eq!(code, 0);
    assert!(out.contains("Usage"), "{out}");
}

#[test]
fn run_subcommand_and_exit_codes() {
    // Probe the binary itself: --version exits 0.
    let (code, out, err) = run(&["run", "--", bin(), "--version"]);
    assert_eq!(code, 0, "stderr: {err}");
    assert!(out.contains("probevet"));
    // Spawn error -> 127.
    let (code, _, _) = run(&["run", "--", "/nonexistent/definitely-not-a-cli"]);
    assert_eq!(code, 127);
    // Isolation refusal -> 125, nothing spawned.
    let (code, _, err) = run(&["run", "--require-tier", "1", "--", bin(), "--version"]);
    assert_eq!(code, 125, "stderr: {err}");
    // JSON mode.
    let (code, out, _) = run(&["run", "--json", "--", bin(), "--version"]);
    assert_eq!(code, 0);
    assert!(out.contains("\"status\":\"ok\""), "{out}");
    assert!(out.contains("\"isolation\":\"tier0\""), "{out}");
}

#[test]
fn batch_jsonl_and_parse_failure_runs_nothing() {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"));
    let spec_path = dir.join(format!("probevet-specs-{}.jsonl", std::process::id()));
    let mut f = std::fs::File::create(&spec_path).unwrap();
    writeln!(
        f,
        "{{\"id\":\"self-version\",\"program\":{:?},\"args\":[\"--version\"]}}",
        bin()
    )
    .unwrap();
    writeln!(
        f,
        "{{\"id\":\"missing\",\"program\":\"/nonexistent/nope\",\"args\":[]}}"
    )
    .unwrap();
    drop(f);
    let (code, out, _) = run(&["batch", spec_path.to_str().unwrap(), "--workers", "2"]);
    assert_eq!(code, 1, "one probe failed: {out}");
    assert!(out.contains("self-version status=ok"), "{out}");
    assert!(out.contains("missing status=spawn-error"), "{out}");

    // Bad line: exit 2.
    let bad_path = dir.join(format!("probevet-bad-{}.jsonl", std::process::id()));
    std::fs::write(&bad_path, "{\"program\": 123}\n").unwrap();
    let (code, _, _) = run(&["batch", bad_path.to_str().unwrap()]);
    assert_eq!(code, 2);
}

#[test]
fn doctor_reports_tier0() {
    let (code, out, _) = run(&["doctor", "--json"]);
    assert_eq!(code, 0);
    assert!(out.contains("\"supported_isolation\":\"tier0\""), "{out}");
}

#[test]
fn mcp_initialize_list_and_call() {
    let mut child = Command::new(bin())
        .arg("mcp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn mcp");
    let call = format!(
        r#"{{"jsonrpc":"2.0","id":3,"method":"tools/call","params":{{"name":"probe_run","arguments":{{"program":{:?},"args":["--version"]}}}}}}"#,
        bin()
    );
    let reqs = format!(
        "{}\n{}\n{call}\n",
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"tools/list"}"#
    );
    child
        .stdin
        .take()
        .unwrap()
        .write_all(reqs.as_bytes())
        .unwrap();
    let out = child.wait_with_output().unwrap();
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    assert!(text.contains("\"name\":\"probevet\""), "{text}");
    assert!(text.contains("probe_batch"), "{text}");
    assert!(text.contains("status"), "{text}");
    assert_eq!(text.lines().count(), 3, "{text}");
}
