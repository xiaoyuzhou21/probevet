//! probevet CLI: run / batch / bench / doctor / mcp.
//! Chinese interface by default; `--lang en` switches, locale is followed
//! when it clearly says zh or en (LC_ALL > LC_MESSAGES > LANG).

#![deny(unsafe_code)]

mod json;

use json::Value;
use probevet::{
    deterministic_log, run_batch, supported_tier, CwdPolicy, EngineConfig, IsolationTier,
    ProbeResult, ProbeSpec, ProbeStatus,
};
use std::io::{BufRead, Read, Write};
use std::path::PathBuf;
use std::time::{Duration, Instant};

const VERSION: &str = env!("CARGO_PKG_VERSION");

#[derive(Clone, Copy, PartialEq)]
enum Lang {
    Zh,
    En,
}

impl Lang {
    fn t<'a>(&self, zh: &'a str, en: &'a str) -> &'a str {
        match self {
            Lang::Zh => zh,
            Lang::En => en,
        }
    }
}

fn detect_lang(args: &[String]) -> (Lang, Vec<String>) {
    // --lang anywhere before a bare `--` (after that, args are the probe's).
    let mut lang: Option<Lang> = None;
    let mut rest: Vec<String> = Vec::new();
    let mut i = 0;
    let mut after_sep = false;
    while i < args.len() {
        let a = &args[i];
        if after_sep {
            rest.push(a.clone());
            i += 1;
            continue;
        }
        if a == "--" {
            after_sep = true;
            rest.push(a.clone());
            i += 1;
        } else if a == "--lang" && i + 1 < args.len() {
            lang = parse_lang(&args[i + 1]).or(lang);
            i += 2;
        } else if let Some(v) = a.strip_prefix("--lang=") {
            lang = parse_lang(v).or(lang);
            i += 1;
        } else {
            rest.push(a.clone());
            i += 1;
        }
    }
    let lang = lang.unwrap_or_else(|| {
        for var in ["LC_ALL", "LC_MESSAGES", "LANG"] {
            if let Ok(v) = std::env::var(var) {
                let v = v.to_ascii_lowercase();
                if v.starts_with("zh") {
                    return Lang::Zh;
                }
                if v.starts_with("en") {
                    return Lang::En;
                }
                if !v.is_empty() {
                    break;
                }
            }
        }
        Lang::Zh // Chinese by default
    });
    (lang, rest)
}

fn parse_lang(v: &str) -> Option<Lang> {
    match v.to_ascii_lowercase().as_str() {
        "zh" | "zh-cn" | "cn" | "chinese" => Some(Lang::Zh),
        "en" | "en-us" | "english" => Some(Lang::En),
        _ => None,
    }
}

fn main() {
    let raw: Vec<String> = std::env::args().skip(1).collect();
    let (lang, args) = detect_lang(&raw);
    let code = match args.first().map(|s| s.as_str()) {
        Some("run") => cmd_run(lang, &args[1..]),
        Some("batch") => cmd_batch(lang, &args[1..]),
        Some("bench") => cmd_bench(lang, &args[1..]),
        Some("doctor") => cmd_doctor(lang, &args[1..]),
        Some("mcp") => cmd_mcp(lang),
        Some("__fake") => cmd_fake(&args[1..]),
        Some("--version") | Some("-V") | Some("version") => {
            println!("probevet {VERSION}");
            0
        }
        Some("--help") | Some("-h") | Some("help") | None => {
            print!("{}", help_text(lang));
            0
        }
        Some(other) => {
            eprintln!(
                "{}: {other}\n{}",
                lang.t("未知命令", "unknown command"),
                help_text(lang)
            );
            2
        }
    };
    std::process::exit(code);
}

fn help_text(lang: Lang) -> String {
    match lang {
        Lang::Zh => format!(
            "probevet {VERSION} — 有界探针执行引擎\n\
             安全并行跑外部命令：超时/进程组 kill/输出上限/全局预算/确定性日志。\n\
             Tier0 有界执行，不是通用沙箱（无文件/网络隔离）；要求更高隔离等级会拒绝执行，绝不静默降级。\n\
             \n用法：\n\
             \x20 probevet run [--timeout-ms N] [--cap BYTES] [--discard-budget BYTES]\n\
             \x20              [--env KEY=VAL]... [--cwd DIR | --scratch] [--require-tier N]\n\
             \x20              [--json] -- 程序 [参数...]\n\
             \x20 probevet batch <规格.jsonl|-> [--workers N] [--global-budget-ms N]\n\
             \x20              [--require-tier N] [--json]\n\
             \x20 probevet bench [--workers N] [--reps N] [--ns 50,200]\n\
             \x20 probevet doctor [--json]     能力与隔离等级自检\n\
             \x20 probevet mcp                 MCP stdio 服务（probe_run/probe_batch/probe_doctor）\n\
             \x20 probevet --help | --version\n\
             \n全局选项：--lang zh|en（任意位置，默认中文，locale 明确为 en 时英文）\n\
             batch 规格每行一个 JSON：{{\"id\":\"a\",\"program\":\"git\",\"args\":[\"--version\"],\n\
             \x20 \"timeout_ms\":3000,\"cap_bytes\":65536,\"env\":{{}},\"cwd\":null,\"scratch\":false}}\n\
             run 退出码：透传子进程退出码；124 超时/预算耗尽，125 输出洪泛/隔离不可用/规格无效，127 无法启动。\n\
             batch 退出码：全部 ok 为 0，有任一非 ok 为 1，用法/解析错误为 2。\n"
        ),
        Lang::En => format!(
            "probevet {VERSION} — bounded probe execution engine\n\
             Run external commands safely in parallel: timeout, process-group kill,\n\
             output caps, global budget, deterministic log. Tier 0 bounded execution,\n\
             not a general sandbox (no filesystem/network isolation); requiring a\n\
             higher isolation tier refuses to run — never a silent downgrade.\n\
             \nUsage:\n\
             \x20 probevet run [--timeout-ms N] [--cap BYTES] [--discard-budget BYTES]\n\
             \x20              [--env KEY=VAL]... [--cwd DIR | --scratch] [--require-tier N]\n\
             \x20              [--json] -- PROGRAM [ARGS...]\n\
             \x20 probevet batch <specs.jsonl|-> [--workers N] [--global-budget-ms N]\n\
             \x20              [--require-tier N] [--json]\n\
             \x20 probevet bench [--workers N] [--reps N] [--ns 50,200]\n\
             \x20 probevet doctor [--json]     capability / isolation-tier self-check\n\
             \x20 probevet mcp                 MCP stdio server (probe_run/probe_batch/probe_doctor)\n\
             \x20 probevet --help | --version\n\
             \nGlobal: --lang zh|en anywhere (Chinese by default; English when locale says en)\n\
             Batch spec, one JSON per line: {{\"id\":\"a\",\"program\":\"git\",\"args\":[\"--version\"],\n\
             \x20 \"timeout_ms\":3000,\"cap_bytes\":65536,\"env\":{{}},\"cwd\":null,\"scratch\":false}}\n\
             run exit codes: child's code passes through; 124 timeout/budget,\n\
             125 output-limit/isolation-unavailable/invalid spec, 127 spawn error.\n\
             batch exit codes: 0 all ok, 1 any not ok, 2 usage/parse error.\n"
        ),
    }
}

fn opt(args: &[String], name: &str) -> Option<String> {
    args.windows(2)
        .find(|w| w[0] == name)
        .map(|w| w[1].clone())
        .or_else(|| {
            args.iter()
                .find_map(|a| a.strip_prefix(&format!("{name}=")).map(|v| v.to_string()))
        })
}

fn has_flag(args: &[String], name: &str) -> bool {
    args.iter().any(|a| a == name)
}

fn parse_u64(lang: Lang, args: &[String], name: &str) -> Result<Option<u64>, i32> {
    match opt(args, name) {
        None => Ok(None),
        Some(v) => v.parse::<u64>().map(Some).map_err(|_| {
            eprintln!(
                "{}: {name} {v}",
                lang.t("参数不是非负整数", "not a non-negative integer")
            );
            2
        }),
    }
}

fn require_tier(lang: Lang, args: &[String]) -> Result<IsolationTier, i32> {
    match parse_u64(lang, args, "--require-tier")? {
        None => Ok(IsolationTier::Tier0),
        Some(v) if v <= 3 => Ok(IsolationTier::from_u8(v as u8).unwrap()),
        Some(v) => {
            eprintln!(
                "{}: --require-tier {v} (0..=3)",
                lang.t("隔离等级超出范围", "tier out of range")
            );
            Err(2)
        }
    }
}

fn cmd_run(lang: Lang, args: &[String]) -> i32 {
    let sep = match args.iter().position(|a| a == "--") {
        Some(i) if i + 1 < args.len() => i,
        _ => {
            eprintln!(
                "{}",
                lang.t(
                    "用法：probevet run [选项] -- 程序 [参数...]",
                    "usage: probevet run [options] -- PROGRAM [ARGS...]"
                )
            );
            return 2;
        }
    };
    let opts = &args[..sep];
    let program = args[sep + 1].clone();
    let rest: Vec<&str> = args[sep + 2..].iter().map(|s| s.as_str()).collect();

    let timeout_ms = match parse_u64(lang, opts, "--timeout-ms") {
        Ok(v) => v.unwrap_or(5000),
        Err(c) => return c,
    };
    let cap = match parse_u64(lang, opts, "--cap") {
        Ok(v) => v.unwrap_or(probevet::DEFAULT_CAP_BYTES as u64),
        Err(c) => return c,
    };
    let discard = match parse_u64(lang, opts, "--discard-budget") {
        Ok(v) => v.unwrap_or(probevet::DEFAULT_DISCARD_BUDGET_BYTES),
        Err(c) => return c,
    };
    let tier = match require_tier(lang, opts) {
        Ok(t) => t,
        Err(c) => return c,
    };

    let mut spec = ProbeSpec::new(format!("{program} {}", rest.join(" ")), program, &rest);
    spec.timeout = Duration::from_millis(timeout_ms);
    spec.max_output_bytes = cap as usize;
    spec.max_discarded_bytes = discard;
    for w in opts.windows(2) {
        if w[0] == "--env" {
            match w[1].split_once('=') {
                Some((k, v)) => spec.env.push((k.to_string(), v.to_string())),
                None => {
                    eprintln!(
                        "{}: --env {}",
                        lang.t("需要 KEY=VAL", "needs KEY=VAL"),
                        w[1]
                    );
                    return 2;
                }
            }
        }
    }
    if has_flag(opts, "--scratch") {
        spec.cwd = CwdPolicy::Scratch;
    } else if let Some(dir) = opt(opts, "--cwd") {
        spec.cwd = CwdPolicy::Path(PathBuf::from(dir));
    }

    let config = EngineConfig {
        workers: 1,
        required_isolation: tier,
        install_signal_handlers: true,
        ..Default::default()
    };
    let report = run_batch(&[spec], &config);
    let r = &report.results[0];
    if has_flag(opts, "--json") {
        println!("{}", result_json(r).to_compact());
    } else {
        let _ = std::io::stdout().write_all(&r.stdout);
        let _ = std::io::stderr().write_all(&r.stderr);
        eprintln!(
            "[probevet] {} status={} {}ms tier={}{}",
            lang.t("结果", "result"),
            r.status.label(),
            r.duration.as_millis(),
            r.isolation.label(),
            if r.collect_abandoned {
                lang.t(
                    "（管道被后代占用，输出为部分）",
                    " (pipe held by descendant; partial output)",
                )
            } else {
                ""
            }
        );
        if let ProbeStatus::IsolationUnavailable {
            required,
            available,
        } = r.status
        {
            eprintln!(
                "[probevet] {} {} > {}，{}",
                lang.t("要求隔离等级", "required isolation"),
                required.label(),
                available.label(),
                lang.t(
                    "未启动任何进程（fail-closed）",
                    "nothing was spawned (fail-closed)"
                )
            );
        }
    }
    exit_code_for(&r.status)
}

fn exit_code_for(status: &ProbeStatus) -> i32 {
    match status {
        ProbeStatus::Ok => 0,
        ProbeStatus::NonZero(Some(c)) => (*c).clamp(1, 255),
        ProbeStatus::NonZero(None) => 1,
        ProbeStatus::Timeout | ProbeStatus::BudgetExhausted => 124,
        ProbeStatus::Cancelled => 130,
        ProbeStatus::OutputLimit
        | ProbeStatus::IsolationUnavailable { .. }
        | ProbeStatus::InvalidSpec(_) => 125,
        ProbeStatus::SpawnError(_) => 127,
    }
}

fn spec_from_json(v: &Value, fallback_id: &str) -> Result<ProbeSpec, String> {
    let program = v
        .get("program")
        .and_then(|p| p.as_str())
        .ok_or("missing string field \"program\"")?;
    let id = v.get("id").and_then(|p| p.as_str()).unwrap_or(fallback_id);
    let mut args: Vec<String> = Vec::new();
    if let Some(arr) = v.get("args") {
        for a in arr.as_arr().ok_or("\"args\" must be an array")? {
            args.push(
                a.as_str()
                    .ok_or("\"args\" items must be strings")?
                    .to_string(),
            );
        }
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    let mut spec = ProbeSpec::new(id, program, &arg_refs);
    if let Some(ms) = v.get("timeout_ms") {
        spec.timeout = Duration::from_millis(
            ms.as_u64()
                .ok_or("\"timeout_ms\" must be a non-negative integer")?,
        );
    }
    if let Some(cap) = v.get("cap_bytes") {
        spec.max_output_bytes =
            cap.as_u64()
                .ok_or("\"cap_bytes\" must be a non-negative integer")? as usize;
    }
    if let Some(d) = v.get("discard_budget_bytes") {
        spec.max_discarded_bytes = d
            .as_u64()
            .ok_or("\"discard_budget_bytes\" must be a non-negative integer")?;
    }
    if let Some(env) = v.get("env") {
        match env {
            Value::Obj(pairs) => {
                for (k, val) in pairs {
                    spec.env.push((
                        k.clone(),
                        val.as_str()
                            .ok_or("\"env\" values must be strings")?
                            .to_string(),
                    ));
                }
            }
            _ => return Err("\"env\" must be an object".to_string()),
        }
    }
    if matches!(v.get("scratch"), Some(Value::Bool(true))) {
        spec.cwd = CwdPolicy::Scratch;
    } else if let Some(cwd) = v.get("cwd").and_then(|c| c.as_str()) {
        spec.cwd = CwdPolicy::Path(PathBuf::from(cwd));
    }
    Ok(spec)
}

fn result_json(r: &ProbeResult) -> Value {
    let mut pairs = vec![
        ("index".into(), Value::Num(r.index as f64)),
        ("id".into(), Value::Str(r.id.clone())),
        ("status".into(), Value::Str(r.status.label())),
        (
            "stdout".into(),
            Value::Str(String::from_utf8_lossy(&r.stdout).into_owned()),
        ),
        (
            "stderr".into(),
            Value::Str(String::from_utf8_lossy(&r.stderr).into_owned()),
        ),
        ("stdout_total".into(), Value::Num(r.stdout_total as f64)),
        ("stderr_total".into(), Value::Num(r.stderr_total as f64)),
        ("truncated".into(), Value::Bool(r.truncated)),
        ("collect_abandoned".into(), Value::Bool(r.collect_abandoned)),
        (
            "scratch_cleanup_failed".into(),
            Value::Bool(r.scratch_cleanup_failed),
        ),
        ("isolation".into(), Value::Str(r.isolation.label().into())),
        (
            "fnv1a".into(),
            Value::Str(format!("{:016x}", r.fingerprint())),
        ),
        (
            "duration_ms".into(),
            Value::Num(r.duration.as_millis() as f64),
        ),
    ];
    match &r.status {
        ProbeStatus::SpawnError(m) | ProbeStatus::InvalidSpec(m) => {
            pairs.push(("error".into(), Value::Str(m.clone())));
        }
        ProbeStatus::IsolationUnavailable {
            required,
            available,
        } => {
            pairs.push((
                "required_isolation".into(),
                Value::Str(required.label().into()),
            ));
            pairs.push((
                "available_isolation".into(),
                Value::Str(available.label().into()),
            ));
        }
        _ => {}
    }
    Value::Obj(pairs)
}

fn cmd_batch(lang: Lang, args: &[String]) -> i32 {
    let path = match args.iter().find(|a| !a.starts_with("--")) {
        Some(p) => p.clone(),
        None => {
            eprintln!(
                "{}",
                lang.t(
                    "用法：probevet batch <规格.jsonl|-> [--workers N] [--global-budget-ms N] [--json]",
                    "usage: probevet batch <specs.jsonl|-> [--workers N] [--global-budget-ms N] [--json]"
                )
            );
            return 2;
        }
    };
    let workers = match parse_u64(lang, args, "--workers") {
        Ok(v) => v.unwrap_or(16) as usize,
        Err(c) => return c,
    };
    let budget = match parse_u64(lang, args, "--global-budget-ms") {
        Ok(v) => v.map(Duration::from_millis),
        Err(c) => return c,
    };
    let tier = match require_tier(lang, args) {
        Ok(t) => t,
        Err(c) => return c,
    };

    let text = if path == "-" {
        let mut s = String::new();
        if std::io::stdin().read_to_string(&mut s).is_err() {
            eprintln!("{}", lang.t("读取 stdin 失败", "failed to read stdin"));
            return 2;
        }
        s
    } else {
        match std::fs::read_to_string(&path) {
            Ok(s) => s,
            Err(e) => {
                eprintln!(
                    "{}: {path}: {e}",
                    lang.t("无法读取规格文件", "cannot read spec file")
                );
                return 2;
            }
        }
    };

    // Parse everything first: a bad line fails the batch before anything runs.
    let mut specs: Vec<ProbeSpec> = Vec::new();
    for (lineno, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let parsed =
            json::parse(line).and_then(|v| spec_from_json(&v, &format!("probe-{}", specs.len())));
        match parsed {
            Ok(spec) => specs.push(spec),
            Err(e) => {
                eprintln!(
                    "{} {}: {e}",
                    lang.t("规格解析错误，第", "spec parse error, line"),
                    lineno + 1
                );
                return 2;
            }
        }
    }

    let config = EngineConfig {
        workers,
        global_budget: budget,
        required_isolation: tier,
        install_signal_handlers: true,
        ..Default::default()
    };
    let report = run_batch(&specs, &config);
    if has_flag(args, "--json") {
        for r in &report.results {
            println!("{}", result_json(r).to_compact());
        }
    } else {
        print!("{}", deterministic_log(&report.results));
    }
    let ok = report.results.iter().filter(|r| r.status.is_ok()).count();
    eprintln!(
        "[probevet] {}/{} ok, {}ms{}",
        ok,
        report.results.len(),
        report.wall.as_millis(),
        if report.leaked_readers > 0 {
            format!(" (leaked_readers={})", report.leaked_readers)
        } else {
            String::new()
        }
    );
    if report
        .results
        .iter()
        .any(|r| r.status == ProbeStatus::Cancelled)
    {
        130
    } else if ok == report.results.len() {
        0
    } else {
        1
    }
}

fn cmd_doctor(lang: Lang, args: &[String]) -> i32 {
    let tier = supported_tier();
    if has_flag(args, "--json") {
        let v = Value::Obj(vec![
            ("tool".into(), Value::Str("probevet".into())),
            ("version".into(), Value::Str(VERSION.into())),
            ("platform".into(), Value::Str(std::env::consts::OS.into())),
            ("arch".into(), Value::Str(std::env::consts::ARCH.into())),
            (
                "supported_isolation".into(),
                Value::Str(tier.label().into()),
            ),
            ("process_group_kill".into(), Value::Bool(cfg!(unix))),
            (
                "max_workers".into(),
                Value::Num(probevet::MAX_WORKERS as f64),
            ),
            ("zero_dependencies".into(), Value::Bool(true)),
        ]);
        println!("{}", v.to_compact());
        return 0;
    }
    println!("probevet {VERSION}");
    println!(
        "{}: {} / {}",
        lang.t("平台", "platform"),
        std::env::consts::OS,
        std::env::consts::ARCH
    );
    println!(
        "{}: {} ({})",
        lang.t("可提供的隔离等级", "supported isolation"),
        tier.label(),
        lang.t(
            "有界执行：超时/输出上限/环境白名单/有界收集",
            "bounded execution: timeout, output caps, env allowlist, bounded collect"
        )
    );
    println!(
        "{}: {}",
        lang.t("进程组 kill", "process-group kill"),
        if cfg!(unix) {
            lang.t(
                "有（独立进程组，SIGSTOP→SIGKILL）",
                "yes (own process group, SIGSTOP then SIGKILL)",
            )
        } else {
            lang.t(
                "无（仅杀直接子进程，孙进程可能残留）",
                "no (leader only; grandchildren may survive)",
            )
        }
    );
    println!(
        "{}: Tier1+ {}",
        lang.t("更高隔离", "higher tiers"),
        lang.t(
            "未实现；--require-tier 1 以上会拒绝启动（fail-closed）",
            "not implemented; --require-tier 1+ refuses to spawn (fail-closed)"
        )
    );
    println!(
        "{}",
        lang.t(
            "不是沙箱：无文件/网络/系统调用隔离，探针以你的 uid 运行；setsid 逃逸的后代可能继续运行（引擎保证按时返回，不保证清理）。",
            "Not a sandbox: no filesystem/network/syscall isolation; probes run as your uid; a setsid escapee may keep running (the engine guarantees timely return, not cleanup)."
        )
    );
    0
}

/// Hidden fake CLI for bench: deterministic 10–30ms sleep by id, or hang/spam.
fn cmd_fake(args: &[String]) -> i32 {
    let id: u64 = args.first().and_then(|s| s.parse().ok()).unwrap_or(0);
    let mode = args.get(1).map(|s| s.as_str()).unwrap_or("--help");
    match mode {
        "hang" => {
            std::thread::sleep(Duration::from_secs(60));
            0
        }
        "spam" => {
            let line = "spam line padding padding padding padding\n";
            let mut out = std::io::stdout().lock();
            for _ in 0..(1024 * 1024 / line.len()) {
                let _ = out.write_all(line.as_bytes());
            }
            0
        }
        "--version" => {
            std::thread::sleep(Duration::from_millis(10 + (id.wrapping_mul(37) % 21)));
            println!("fake-cli-{id} 1.2.3");
            0
        }
        _ => {
            std::thread::sleep(Duration::from_millis(10 + (id.wrapping_mul(37) % 21)));
            println!("Usage: fake-cli-{id} [OPTIONS] <COMMAND>");
            println!("Options:\n  --help     Print this help\n  --version  Print version");
            0
        }
    }
}

fn cmd_bench(lang: Lang, args: &[String]) -> i32 {
    let workers = match parse_u64(lang, args, "--workers") {
        Ok(v) => v.unwrap_or(16) as usize,
        Err(c) => return c,
    };
    let reps = match parse_u64(lang, args, "--reps") {
        Ok(v) => v.unwrap_or(3).max(1) as usize,
        Err(c) => return c,
    };
    let ns: Vec<usize> = opt(args, "--ns")
        .unwrap_or_else(|| "50,200".to_string())
        .split(',')
        .filter_map(|v| v.trim().parse().ok())
        .collect();
    if ns.is_empty() {
        eprintln!("{}", lang.t("--ns 需要如 50,200", "--ns needs e.g. 50,200"));
        return 2;
    }
    let exe = match std::env::current_exe() {
        Ok(e) => e,
        Err(e) => {
            eprintln!("current_exe: {e}");
            return 2;
        }
    };
    let specs_for = |n: usize| -> Vec<ProbeSpec> {
        let mut specs = Vec::with_capacity(2 * n);
        for i in 0..n {
            for arg in ["--help", "--version"] {
                let mut s = ProbeSpec::new(
                    format!("cli-{i:03} {arg}"),
                    exe.clone(),
                    &["__fake", &i.to_string(), arg],
                );
                s.timeout = Duration::from_secs(2);
                specs.push(s);
            }
        }
        specs
    };
    // Warmup: page in the binary.
    let _ = run_batch(
        &specs_for(5),
        &EngineConfig {
            workers,
            ..Default::default()
        },
    );
    println!(
        "# probevet bench: workers={workers} reps={reps} ({})",
        lang.t(
            "同引擎 workers=1 为串行对照；交错测量取中位；共享机器绝对值含噪声",
            "serial = same engine workers=1; interleaved, median; shared-machine absolutes are noisy"
        )
    );
    let mut ok = true;
    for &n in &ns {
        let specs = specs_for(n);
        let mut serial_ms = Vec::new();
        let mut parallel_ms = Vec::new();
        for rep in 1..=reps {
            let t = Instant::now();
            let serial = run_batch(
                &specs,
                &EngineConfig {
                    workers: 1,
                    ..Default::default()
                },
            );
            let s_ms = t.elapsed().as_secs_f64() * 1000.0;
            let t = Instant::now();
            let parallel = run_batch(
                &specs,
                &EngineConfig {
                    workers,
                    ..Default::default()
                },
            );
            let p_ms = t.elapsed().as_secs_f64() * 1000.0;
            let all_ok = serial
                .results
                .iter()
                .chain(parallel.results.iter())
                .all(|r| r.status.is_ok());
            let logs_equal =
                deterministic_log(&serial.results) == deterministic_log(&parallel.results);
            if !all_ok || !logs_equal {
                eprintln!("FAIL N={n} rep={rep}: all_ok={all_ok} logs_equal={logs_equal}");
                ok = false;
            }
            println!(
                "N={n} probes={} rep={rep} serial={s_ms:.1}ms parallel({workers}w)={p_ms:.1}ms speedup={:.2}x logs_equal={logs_equal}",
                2 * n,
                s_ms / p_ms
            );
            serial_ms.push(s_ms);
            parallel_ms.push(p_ms);
        }
        let (s_med, p_med) = (median(&mut serial_ms), median(&mut parallel_ms));
        println!(
            "N={n} MEDIAN serial={s_med:.1}ms parallel={p_med:.1}ms speedup={:.2}x",
            s_med / p_med
        );
    }

    // Mixed档: fast probes + hanging probes (timeout-capped).
    let mut mixed: Vec<ProbeSpec> = Vec::new();
    for i in 0..100 {
        let mut s = ProbeSpec::new(
            format!("fast-{i}"),
            exe.clone(),
            &["__fake", &i.to_string(), "--help"],
        );
        s.timeout = Duration::from_secs(2);
        mixed.push(s);
    }
    for i in 0..10 {
        let mut s = ProbeSpec::new(
            format!("hang-{i}"),
            exe.clone(),
            &["__fake", &i.to_string(), "hang"],
        );
        s.timeout = Duration::from_millis(300);
        mixed.push(s);
    }
    let t = Instant::now();
    let serial = run_batch(
        &mixed,
        &EngineConfig {
            workers: 1,
            ..Default::default()
        },
    );
    let s_ms = t.elapsed().as_secs_f64() * 1000.0;
    let t = Instant::now();
    let parallel = run_batch(
        &mixed,
        &EngineConfig {
            workers,
            ..Default::default()
        },
    );
    let p_ms = t.elapsed().as_secs_f64() * 1000.0;
    let logs_equal = deterministic_log(&serial.results) == deterministic_log(&parallel.results);
    let timeouts = parallel
        .results
        .iter()
        .filter(|r| r.status == ProbeStatus::Timeout)
        .count();
    println!(
        "MIXED fast=100 hang=10(timeout=300ms) serial={s_ms:.1}ms parallel({workers}w)={p_ms:.1}ms speedup={:.2}x timeouts={timeouts} logs_equal={logs_equal}",
        s_ms / p_ms
    );
    if !logs_equal || timeouts != 10 {
        ok = false;
    }
    if ok {
        0
    } else {
        1
    }
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let m = v.len() / 2;
    if v.len() % 2 == 1 {
        v[m]
    } else {
        (v[m - 1] + v[m]) / 2.0
    }
}

// ---------------------------------------------------------------------------
// MCP stdio server (JSON-RPC 2.0, newline-delimited).
// ---------------------------------------------------------------------------

fn cmd_mcp(_lang: Lang) -> i32 {
    let stdin = std::io::stdin();
    let mut out = std::io::stdout().lock();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        if line.trim().is_empty() {
            continue;
        }
        let Ok(req) = json::parse(&line) else {
            let resp = rpc_error(Value::Null, -32700, "parse error");
            let _ = writeln!(out, "{}", resp.to_compact());
            let _ = out.flush();
            continue;
        };
        let id = req.get("id").cloned();
        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("");
        let params = req.get("params").cloned().unwrap_or(Value::Null);
        let response = match method {
            "initialize" => {
                let pv = params
                    .get("protocolVersion")
                    .and_then(|v| v.as_str())
                    .unwrap_or("2024-11-05")
                    .to_string();
                Some(rpc_result(
                    id.clone().unwrap_or(Value::Null),
                    Value::Obj(vec![
                        ("protocolVersion".into(), Value::Str(pv)),
                        (
                            "capabilities".into(),
                            Value::Obj(vec![("tools".into(), Value::Obj(vec![]))]),
                        ),
                        (
                            "serverInfo".into(),
                            Value::Obj(vec![
                                ("name".into(), Value::Str("probevet".into())),
                                ("version".into(), Value::Str(VERSION.into())),
                            ]),
                        ),
                    ]),
                ))
            }
            "ping" => Some(rpc_result(
                id.clone().unwrap_or(Value::Null),
                Value::Obj(vec![]),
            )),
            "tools/list" => Some(rpc_result(
                id.clone().unwrap_or(Value::Null),
                Value::Obj(vec![("tools".into(), Value::Arr(mcp_tools()))]),
            )),
            "tools/call" => Some(mcp_call(id.clone().unwrap_or(Value::Null), &params)),
            _ if id.is_none() => None, // notification: no reply
            _ => Some(rpc_error(
                id.clone().unwrap_or(Value::Null),
                -32601,
                "method not found",
            )),
        };
        if let Some(resp) = response {
            let _ = writeln!(out, "{}", resp.to_compact());
            let _ = out.flush();
        }
    }
    0
}

fn rpc_result(id: Value, result: Value) -> Value {
    Value::Obj(vec![
        ("jsonrpc".into(), Value::Str("2.0".into())),
        ("id".into(), id),
        ("result".into(), result),
    ])
}

fn rpc_error(id: Value, code: i64, message: &str) -> Value {
    Value::Obj(vec![
        ("jsonrpc".into(), Value::Str("2.0".into())),
        ("id".into(), id),
        (
            "error".into(),
            Value::Obj(vec![
                ("code".into(), Value::Num(code as f64)),
                ("message".into(), Value::Str(message.into())),
            ]),
        ),
    ])
}

fn mcp_tools() -> Vec<Value> {
    let probe_schema = |extra: Vec<(String, Value)>| {
        let mut props = vec![
            (
                "program".into(),
                Value::Obj(vec![("type".into(), Value::Str("string".into()))]),
            ),
            (
                "args".into(),
                Value::Obj(vec![
                    ("type".into(), Value::Str("array".into())),
                    (
                        "items".into(),
                        Value::Obj(vec![("type".into(), Value::Str("string".into()))]),
                    ),
                ]),
            ),
            (
                "timeout_ms".into(),
                Value::Obj(vec![("type".into(), Value::Str("integer".into()))]),
            ),
            (
                "cap_bytes".into(),
                Value::Obj(vec![("type".into(), Value::Str("integer".into()))]),
            ),
            (
                "discard_budget_bytes".into(),
                Value::Obj(vec![("type".into(), Value::Str("integer".into()))]),
            ),
            (
                "scratch".into(),
                Value::Obj(vec![("type".into(), Value::Str("boolean".into()))]),
            ),
            (
                "cwd".into(),
                Value::Obj(vec![("type".into(), Value::Str("string".into()))]),
            ),
        ];
        props.extend(extra);
        Value::Obj(vec![
            ("type".into(), Value::Str("object".into())),
            ("properties".into(), Value::Obj(props)),
            (
                "required".into(),
                Value::Arr(vec![Value::Str("program".into())]),
            ),
        ])
    };
    vec![
        Value::Obj(vec![
            ("name".into(), Value::Str("probe_run".into())),
            (
                "description".into(),
                Value::Str(
                    "Run one external command with bounds (timeout, output cap, env allowlist, no shell). Tier0 bounded execution, not a sandbox. Returns status, capped stdout/stderr (lossy UTF-8), totals, truncation and isolation tier.".into(),
                ),
            ),
            (
                "inputSchema".into(),
                probe_schema(vec![(
                    "require_tier".into(),
                    Value::Obj(vec![("type".into(), Value::Str("integer".into()))]),
                )]),
            ),
        ]),
        Value::Obj(vec![
            ("name".into(), Value::Str("probe_batch".into())),
            (
                "description".into(),
                Value::Str(
                    "Run many probes in parallel with a bounded worker pool and optional global budget. Results in input order with a deterministic log. Max 1000 probes per call.".into(),
                ),
            ),
            (
                "inputSchema".into(),
                Value::Obj(vec![
                    ("type".into(), Value::Str("object".into())),
                    (
                        "properties".into(),
                        Value::Obj(vec![
                            (
                                "probes".into(),
                                Value::Obj(vec![
                                    ("type".into(), Value::Str("array".into())),
                                    ("items".into(), probe_schema(vec![])),
                                ]),
                            ),
                            ("workers".into(), Value::Obj(vec![("type".into(), Value::Str("integer".into()))])),
                            ("global_budget_ms".into(), Value::Obj(vec![("type".into(), Value::Str("integer".into()))])),
                            ("require_tier".into(), Value::Obj(vec![("type".into(), Value::Str("integer".into()))])),
                        ]),
                    ),
                    (
                        "required".into(),
                        Value::Arr(vec![Value::Str("probes".into())]),
                    ),
                ]),
            ),
        ]),
        Value::Obj(vec![
            ("name".into(), Value::Str("probe_doctor".into())),
            (
                "description".into(),
                Value::Str(
                    "Report platform, supported isolation tier (Tier0 only; higher tiers fail closed), process-group kill availability and worker cap.".into(),
                ),
            ),
            (
                "inputSchema".into(),
                Value::Obj(vec![
                    ("type".into(), Value::Str("object".into())),
                    ("properties".into(), Value::Obj(vec![])),
                ]),
            ),
        ]),
    ]
}

fn mcp_text_result(id: Value, payload: Value, is_error: bool) -> Value {
    rpc_result(
        id,
        Value::Obj(vec![
            (
                "content".into(),
                Value::Arr(vec![Value::Obj(vec![
                    ("type".into(), Value::Str("text".into())),
                    ("text".into(), Value::Str(payload.to_compact())),
                ])]),
            ),
            ("structuredContent".into(), payload),
            ("isError".into(), Value::Bool(is_error)),
        ]),
    )
}

fn mcp_call(id: Value, params: &Value) -> Value {
    let name = params.get("name").and_then(|n| n.as_str()).unwrap_or("");
    let args = params
        .get("arguments")
        .cloned()
        .unwrap_or(Value::Obj(vec![]));
    let tier = match args.get("require_tier").and_then(|v| v.as_u64()) {
        None => IsolationTier::Tier0,
        Some(v) if v <= 3 => IsolationTier::from_u8(v as u8).unwrap(),
        Some(_) => {
            return mcp_text_result(
                id,
                Value::Obj(vec![(
                    "error".into(),
                    Value::Str("require_tier must be 0..=3".into()),
                )]),
                true,
            )
        }
    };
    match name {
        "probe_doctor" => mcp_text_result(
            id,
            Value::Obj(vec![
                ("tool".into(), Value::Str("probevet".into())),
                ("version".into(), Value::Str(VERSION.into())),
                ("platform".into(), Value::Str(std::env::consts::OS.into())),
                ("supported_isolation".into(), Value::Str(supported_tier().label().into())),
                ("process_group_kill".into(), Value::Bool(cfg!(unix))),
                ("max_workers".into(), Value::Num(probevet::MAX_WORKERS as f64)),
                (
                    "note".into(),
                    Value::Str("Tier0 bounded execution, not a sandbox; require_tier above 0 fails closed.".into()),
                ),
            ]),
            false,
        ),
        "probe_run" => match spec_from_json(&args, "probe-0") {
            Ok(spec) => {
                let report = run_batch(
                    &[spec],
                    &EngineConfig {
                        workers: 1,
                        required_isolation: tier,
                        ..Default::default()
                    },
                );
                mcp_text_result(id, result_json(&report.results[0]), false)
            }
            Err(e) => mcp_text_result(
                id,
                Value::Obj(vec![("error".into(), Value::Str(e))]),
                true,
            ),
        },
        "probe_batch" => {
            let Some(items) = args.get("probes").and_then(|p| p.as_arr()) else {
                return mcp_text_result(
                    id,
                    Value::Obj(vec![("error".into(), Value::Str("\"probes\" array required".into()))]),
                    true,
                );
            };
            if items.len() > 1000 {
                return mcp_text_result(
                    id,
                    Value::Obj(vec![(
                        "error".into(),
                        Value::Str("max 1000 probes per call".into()),
                    )]),
                    true,
                );
            }
            let mut specs = Vec::new();
            for (i, item) in items.iter().enumerate() {
                match spec_from_json(item, &format!("probe-{i}")) {
                    Ok(s) => specs.push(s),
                    Err(e) => {
                        return mcp_text_result(
                            id,
                            Value::Obj(vec![(
                                "error".into(),
                                Value::Str(format!("probes[{i}]: {e}")),
                            )]),
                            true,
                        )
                    }
                }
            }
            let workers = args
                .get("workers")
                .and_then(|v| v.as_u64())
                .unwrap_or(16) as usize;
            let budget = args
                .get("global_budget_ms")
                .and_then(|v| v.as_u64())
                .map(Duration::from_millis);
            let report = run_batch(
                &specs,
                &EngineConfig {
                    workers,
                    global_budget: budget,
                    required_isolation: tier,
                    ..Default::default()
                },
            );
            let payload = Value::Obj(vec![
                (
                    "results".into(),
                    Value::Arr(report.results.iter().map(result_json).collect()),
                ),
                (
                    "deterministic_log".into(),
                    Value::Str(deterministic_log(&report.results)),
                ),
                ("leaked_readers".into(), Value::Num(report.leaked_readers as f64)),
                ("wall_ms".into(), Value::Num(report.wall.as_millis() as f64)),
            ]);
            mcp_text_result(id, payload, false)
        }
        _ => rpc_error(id, -32602, "unknown tool"),
    }
}
