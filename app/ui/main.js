"use strict";
const { invoke } = window.__TAURI__.core;
const $ = (id) => document.getElementById(id);
const esc = (s) => String(s ?? "").replace(/[&<>"']/g, (c) =>
  ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" }[c]));

// Split a command line into argv, honoring single/double quotes.
// No shell is involved anywhere: this only builds the argv array.
function splitArgv(line) {
  const out = []; let cur = "", quote = null, started = false;
  for (const ch of line) {
    if (quote) {
      if (ch === quote) quote = null; else cur += ch;
    } else if (ch === '"' || ch === "'") { quote = ch; started = true; }
    else if (/\s/.test(ch)) {
      if (started || cur) { out.push(cur); cur = ""; started = false; }
    } else { cur += ch; started = true; }
  }
  if (quote) throw new Error("引号没闭合：" + line);
  if (started || cur) out.push(cur);
  return out;
}

const STATUS_ZH = {
  ok: ["ok", "正常"], timeout: ["bad", "超时已杀"], "output-limit": ["bad", "输出洪泛已停"],
  "spawn-error": ["bad", "启动失败"], "budget-exhausted": ["warn", "预算耗尽未启动"],
  "tier-unavailable": ["bad", "隔离等级不可用"],
};

function setBusy(busy, msg) {
  ["runBtn", "batchBtn", "doctorBtn", "pickBtn"].forEach((id) => { $(id).disabled = busy; });
  $("status").innerHTML = busy ? '<span class="spin"></span>' + esc(msg) : esc(msg || "");
}

function render(title, r) {
  const rows = (r.results || []).map((x) => {
    if (x && x.tool === "probevet" && x.supported_isolation) {
      return '<li><span class="tag ok">doctor</span>平台 ' + esc(x.platform) + "/" + esc(x.arch) +
        " · 隔离 " + esc(x.supported_isolation) + " · 进程组 kill " + (x.process_group_kill ? "支持" : "不支持") +
        " · 最大 worker " + esc(x.max_workers) + " · 零依赖 " + (x.zero_dependencies ? "是" : "否") + "</li>";
    }
    const st = STATUS_ZH[x.status] || ["warn", x.status || "?"];
    const out = (x.stdout || "").slice(0, 2000);
    return '<li><span class="tag ' + st[0] + '">' + esc(st[1]) + "</span><b>" + esc(x.id || "") + "</b>" +
      " · " + esc(x.duration_ms) + "ms · stdout " + esc(x.stdout_total) + "B / stderr " + esc(x.stderr_total) + "B" +
      (x.truncated ? " · 已截断" : "") + (x.collect_abandoned ? " · 收集已放弃（后代占管道）" : "") +
      (x.error ? "<br>错误：" + esc(x.error) : "") +
      (out ? '<pre class="raw" style="margin:10px 0 0">' + esc(out) + "</pre>" : "") + "</li>";
  }).join("");
  const html = '<article class="report"><div class="report-head"><p class="report-file">' + esc(title) +
    '</p></div>' + (rows ? '<ul class="list">' + rows + "</ul>" : "") +
    (r.stderr ? '<div class="stderr-box">' + esc(r.stderr) + "</div>" : "") +
    '<div class="report-foot"><div class="exit-row"><span class="exit-code">exit ' + esc(r.exit_code) +
    "</span><span>run 透传子进程退出码（124 超时 · 125 洪泛/规格无效 · 127 无法启动）；batch 全 ok 为 0，有非 ok 为 1</span></div></div></article>";
  $("reports").insertAdjacentHTML("afterbegin", html);
  $("clearBtn").hidden = false;
}

$("runBtn").addEventListener("click", async () => {
  let argv;
  try { argv = splitArgv($("cmd").value.trim()); }
  catch (e) { setBusy(false, "出错了：" + e.message); return; }
  if (!argv.length) { setBusy(false, "先填要跑的命令，比如 git --version"); return; }
  setBusy(true, "探针运行中（超时 " + $("timeout").value + "ms）…");
  try {
    const r = await invoke("run_probe", {
      program: argv[0], args: argv.slice(1),
      timeoutMs: Number($("timeout").value) || 3000,
      capBytes: Number($("cap").value) || 65536,
    });
    render(argv.join(" "), r); setBusy(false, "运行完成。");
  } catch (e) { setBusy(false, "出错了：" + e); }
});

$("batchBtn").addEventListener("click", async () => {
  setBusy(true, "批量探针运行中…");
  try {
    const r = await invoke("run_batch", {
      spec: $("spec").value,
      workers: Number($("workers").value) || 8,
      globalBudgetMs: Number($("budget").value) || 60000,
    });
    render("批量探针结果", r); setBusy(false, "批量运行完成。");
  } catch (e) { setBusy(false, "出错了：" + e); }
});

$("doctorBtn").addEventListener("click", async () => {
  setBusy(true, "自检中…");
  try { render("能力自检 doctor", await invoke("doctor")); setBusy(false, "自检完成。"); }
  catch (e) { setBusy(false, "出错了：" + e); }
});

$("pickBtn").addEventListener("click", async () => {
  try {
    const text = await invoke("pick_spec");
    if (text != null) { $("spec").value = text; setBusy(false, "规格已载入，点「运行批量探针」。"); }
  } catch (e) { setBusy(false, "出错了：" + e); }
});

$("clearBtn").addEventListener("click", () => {
  $("reports").innerHTML = ""; $("clearBtn").hidden = true; setBusy(false, "");
});
