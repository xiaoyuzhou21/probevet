//! probevet desktop app — 探针配置/运行/展示。
//!
//! Thin shell around the bundled `probevet` CLI sidecar: configure a
//! single probe or a JSONL batch in the GUI, run it through the same
//! bounded engine (timeout + process-group kill, output caps, global
//! budget), and see per-probe status/output. Tier 0 bounded execution,
//! NOT a sandbox — the UI says so in plain Chinese.

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde::Serialize;
use tauri_plugin_dialog::DialogExt;

fn sidecar_file_name() -> &'static str {
    if cfg!(windows) {
        "probevet.exe"
    } else {
        "probevet"
    }
}

/// PROBEVET_BIN override, then next to this executable (where Tauri's
/// externalBin sidecar lands in every bundle), then dev fallbacks.
fn sidecar_candidates() -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Ok(p) = std::env::var("PROBEVET_BIN") {
        let p = p.trim();
        if !p.is_empty() {
            out.push(PathBuf::from(p));
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            out.push(dir.join(sidecar_file_name()));
            out.push(dir.join("binaries").join(sidecar_file_name()));
        }
        for ancestor in exe.ancestors() {
            out.push(
                ancestor
                    .join("target")
                    .join("release")
                    .join(sidecar_file_name()),
            );
        }
    }
    out.push(Path::new("../../target/release").join(sidecar_file_name()));
    out.push(Path::new("../target/release").join(sidecar_file_name()));
    out
}

fn resolve_sidecar() -> Result<PathBuf, String> {
    let me = std::env::current_exe().ok();
    for cand in sidecar_candidates() {
        if !cand.is_file() {
            continue;
        }
        if let (Some(me), Ok(canon)) = (&me, cand.canonicalize()) {
            if let Ok(me_canon) = me.canonicalize() {
                if canon == me_canon {
                    continue;
                }
            }
        }
        return Ok(cand);
    }
    Err("找不到打包的 probevet 程序（sidecar）。如果你是自己从源码构建的，先在仓库根目录 cargo build --release，再按 app/README.md 把 CLI 复制成 src-tauri/binaries/probevet-<target-triple>。".to_string())
}

#[derive(Serialize)]
struct RunResult {
    stdout: String,
    stderr: String,
    exit_code: Option<i32>,
    /// One parsed JSON object per stdout line (batch/run --json).
    results: Vec<serde_json::Value>,
}

fn run_sidecar(args: &[String]) -> Result<RunResult, String> {
    let bin = resolve_sidecar()?;
    let output = Command::new(&bin)
        .args(args)
        .output()
        .map_err(|e| format!("启动 probevet 引擎失败：{}（{e}）", bin.display()))?;
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr).into_owned();
    let results = stdout
        .lines()
        .filter_map(|l| serde_json::from_str::<serde_json::Value>(l.trim()).ok())
        .collect();
    Ok(RunResult {
        stdout,
        stderr,
        exit_code: output.status.code(),
        results,
    })
}

#[tauri::command]
async fn run_probe(
    program: String,
    args: Vec<String>,
    timeout_ms: u64,
    cap_bytes: u64,
) -> Result<RunResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if program.trim().is_empty() {
            return Err("先填要跑的程序，比如 git".to_string());
        }
        let mut argv: Vec<String> = vec![
            "run".into(),
            "--json".into(),
            "--timeout-ms".into(),
            timeout_ms.clamp(100, 600_000).to_string(),
            "--cap".into(),
            cap_bytes.clamp(1024, 16 * 1024 * 1024).to_string(),
            "--".into(),
            program,
        ];
        argv.extend(args);
        run_sidecar(&argv)
    })
    .await
    .map_err(|e| format!("探针任务意外中断：{e}"))?
}

#[tauri::command]
async fn run_batch(spec: String, workers: u64, global_budget_ms: u64) -> Result<RunResult, String> {
    tauri::async_runtime::spawn_blocking(move || {
        if spec.trim().is_empty() {
            return Err("批量规格是空的：每行一个 JSON 探针".to_string());
        }
        // Spec goes through a private temp file; argv stays an array,
        // no shell ever sees the user's text.
        let path =
            std::env::temp_dir().join(format!("probevet-app-spec-{}.jsonl", std::process::id()));
        {
            let mut f =
                std::fs::File::create(&path).map_err(|e| format!("写临时规格文件失败：{e}"))?;
            f.write_all(spec.as_bytes())
                .map_err(|e| format!("写临时规格文件失败：{e}"))?;
        }
        let argv: Vec<String> = vec![
            "batch".into(),
            path.to_string_lossy().into_owned(),
            "--json".into(),
            "--workers".into(),
            workers.clamp(1, 64).to_string(),
            "--global-budget-ms".into(),
            global_budget_ms.clamp(100, 3_600_000).to_string(),
        ];
        let out = run_sidecar(&argv);
        let _ = std::fs::remove_file(&path);
        out
    })
    .await
    .map_err(|e| format!("批量探针任务意外中断：{e}"))?
}

#[tauri::command]
async fn doctor() -> Result<RunResult, String> {
    tauri::async_runtime::spawn_blocking(move || run_sidecar(&["doctor".into(), "--json".into()]))
        .await
        .map_err(|e| format!("自检任务意外中断：{e}"))?
}

/// Pick a .jsonl spec file and return its text for the batch editor.
#[tauri::command]
async fn pick_spec(app: tauri::AppHandle) -> Result<Option<String>, String> {
    let picked = tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title("选一个探针规格 .jsonl")
            .add_filter("探针规格", &["jsonl", "json", "txt"])
            .blocking_pick_file()
    })
    .await
    .map_err(|e| format!("打开选文件窗口失败：{e}"))?;
    match picked {
        Some(tauri_plugin_dialog::FilePath::Path(p)) => {
            let meta = std::fs::metadata(&p).map_err(|e| format!("读不到这个文件：{e}"))?;
            if meta.len() > 4 * 1024 * 1024 {
                return Err(
                    "规格文件超过 4 MiB，桌面版不直接载入；请用命令行 probevet batch".to_string(),
                );
            }
            std::fs::read_to_string(&p)
                .map(Some)
                .map_err(|e| format!("读规格文件失败：{e}"))
        }
        Some(tauri_plugin_dialog::FilePath::Url(u)) => {
            Err(format!("选到的是链接而不是本地文件：{u}"))
        }
        None => Ok(None),
    }
}

fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_dialog::init())
        .invoke_handler(tauri::generate_handler![
            run_probe, run_batch, doctor, pick_spec
        ])
        .run(tauri::generate_context!())
        .expect("error while running probevet app");
}
