**🌐 语言 / Language：简体中文 | [English](README.md)**

# probevet

> 🧭 **统一入口**：这个小工具现在收在 [守验 guardvet](https://github.com/xiaoyuzhou21/guardvet) 一个入口里
> （`guardvet probe`；一个二进制 + 一个 MCP 服务器 + 一个路由 Skill，全部工具清单与安装方法都在里面）。
> 本仓保留、照常可用，维护降频为周巡检，修 bug 和真实反馈照样欢迎。
> 主线在 [pipefit](https://github.com/xiaoyuzhou21/pipefit)，主推 [unpackvet](https://github.com/xiaoyuzhou21/unpackvet)。

**并行跑外部命令——把所有能挂死你的轴都封上界。**

[![CI](https://img.shields.io/github/actions/workflow/status/xiaoyuzhou21/probevet/ci.yml?branch=main&label=CI)](https://github.com/xiaoyuzhou21/probevet/actions)
[![Release](https://img.shields.io/github/v/release/xiaoyuzhou21/probevet)](https://github.com/xiaoyuzhou21/probevet/releases)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

**约 561 KiB · 零依赖（纯 std Rust）· CLI + 库 + MCP · Linux/macOS/Windows。**
安装：下载 [Release 二进制](https://github.com/xiaoyuzhou21/probevet/releases)，或
`git clone https://github.com/xiaoyuzhou21/probevet && cd probevet && cargo build --release`

`probevet` 是**有界探针执行引擎**：把大量外部命令（「探针」，比如在 CI 或
agent 工具里对几百个 CLI 扫 `--help`/`--version`）放进有界线程池并行跑，
每个能挂死或耗尽调用方的轴都有硬上界：

- **超时 + 进程组 kill**——每探针独立 deadline；Unix 上每探针独立进程组，
  超时先冻结（SIGSTOP）再整组 SIGKILL，然后才 reap leader：普通后代不
  残留，reap 后绝不再对旧 pgid 发信号（防 pgid 复用误杀）。
- **输出上限 + 洪泛预算**——每流保留字节上限，超限继续排水并计数；丢弃
  字节超过洪泛预算就以 `output-limit` 终止，不让 reader CPU 无界燃烧。
- **有界收集**——leader 已退出但后代占着管道时，只等一小段宽限就带部分
  输出返回并标记 `collect_abandoned`，永不等 EOF 等到天荒地老。
- **全局预算**——整批 deadline，排队时间计入；预算耗尽后排队的探针不
  再启动。
- **无 shell、环境白名单、stdin 关闭**——argv 数组直接 exec，环境清空只留
  `PATH`（加显式变量），可选私有 scratch 工作目录（0700、独占创建、事后
  清理）。
- **确定性日志**——结果按输入序返回；日志行不含耗时信息，相同探针输出在
  任意 worker 数下逐字节相同，可直接在 CI 里 diff。
- **隔离分级、fail-closed**——本构建只有 **Tier 0**（有界执行）。要求
  Tier 1 以上会拒绝启动任何进程并在每条结果里写明，绝不静默降级。

> **不是沙箱。** Tier 0 没有文件/网络/系统调用/CPU/内存/进程数隔离，探针
> 以你的 uid 运行；后代调用 `setsid` 可逃逸进程组 kill（引擎仍按时返回并
> 标记——保活性，不保遏制）。不要拿它跑真正不可信的二进制指望隔离。
> 完整模型见 [SECURITY.md](SECURITY.md)。

```console
$ probevet run --timeout-ms 3000 -- git --version
$ probevet batch probes.jsonl --workers 16 --global-budget-ms 60000
$ probevet doctor
$ probevet mcp        # MCP stdio：probe_run / probe_batch / probe_doctor
```

批量规格是 JSONL，每行一个探针：

```json
{"id":"git-help","program":"git","args":["--help"],"timeout_ms":3000,"cap_bytes":65536}
{"id":"rg-version","program":"rg","args":["--version"],"timeout_ms":3000,"scratch":true}
```

输出确定性日志（或 `--json` 逐条 JSON）：

```text
0000 git-help status=ok stdout=8192B stderr=0B truncated=true abandoned=false tier=tier0 fnv1a=…
```

## 实测

同一引擎 `workers=1` 对 `workers=16`，交错测量、3 次取中位；假 CLI 每探针
确定性睡眠 10–30ms（均值 20ms）；共享 4 vCPU VM（测量时 load≈2.7–4.5，
绝对值含噪声，配对倍数才是结论）。2026-12-28 两轮完整测量：

| 场景 | 串行中位 | 并行（16w）中位 | 加速 |
| --- | --- | --- | --- |
| 50 CLI × help+version（100 探针） | 2182–2245 ms | 152 ms | **14.3–14.8×** |
| 200 CLI × help+version（400 探针） | 9039–9239 ms | 663–854 ms | **10.8–13.6×** |
| 混合：100 快 + 10 挂死（300ms 超时） | 5269–5280 ms | 443–503 ms | **10.5–11.9×** |

每轮串/并行确定性日志逐字节相等，10 个挂死探针全部被超时封顶。原型在
高负载（load≈21）下测得约 8×；倍数随负载与探针等待占比变化——CPU 型探针
受核数限制，不受 worker 数限制。复现：
`probevet bench --workers 16 --reps 3 --ns 50,200`。口径与诚实标注见
[BENCH.md](BENCH.md)。

## 安装（一键 / 让 AI 装 / 手动）

macOS / Linux 一行搞定（自动识别系统、校验 SHA256、装到 `~/.local/bin`，不用 sudo）：

```sh
curl -fsSL https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/install.sh | sh
```

Windows PowerShell：

```powershell
irm https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/install.ps1 | iex
```

> 不放心 `curl | sh` 很正常：脚本很短，先打开 [install.sh](install.sh)
> 看完再跑，或者到 [Releases](https://github.com/xiaoyuzhou21/probevet/releases)
> 手动下载并核对 `SHA256SUMS.txt`。装好后运行 `probevet --version` 验证。

**让 AI 帮你装**——把这一句话复制给你的 AI agent：

> 帮我安装 probevet：按 https://raw.githubusercontent.com/xiaoyuzhou21/probevet/main/llms.txt 操作，装完运行 `probevet --version` 和 `probevet doctor` 验证。

也可用 Cargo 安装：`cargo install probevet`（[crates.io](https://crates.io/crates/probevet)）。

作 Rust 库使用：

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

## 界面语言

中文默认；`--lang en` 切换（任意位置可用），locale 明确为 `en`
（LC_ALL > LC_MESSAGES > LANG）时自动英文，`--lang zh` 强制中文。

## 退出码

`run`：透传子进程退出码；`124` 超时/预算耗尽，`125` 输出洪泛/隔离不可用/
规格无效，`127` 无法启动，`130` 被 SIGINT/SIGTERM 取消（在飞探针整组终止）。`batch`：`0` 全部 ok，`1` 有探针非 ok，`2`
用法/解析错误（规格行有误时整批不启动任何探针）。

## 与同类工具的区别

单命令封装（duct、subprocess、wait-timeout、command-seam）解决「跑一个
子进程带超时」；OS 沙箱（bubblewrap、nsjail、Landlock 系）解决单平台真
隔离。probevet 的位置在两者之间的批量层：有界并行探针 + 全局预算 + 跨
worker 确定性日志 + 洪泛/收集上界 + 隔离分级 fail-closed，跨平台、零
依赖，可作库、CLI 或 MCP 服务嵌入。需要真隔离请用沙箱；probevet 会在
Tier 1+ 时明说拒绝，而不是假装。

## 桌面版 App（探针配置 / 运行 / 展示）

不用命令行也能跑探针：桌面版里填一条命令或贴一整批 JSONL 规格，
超时、输出上限、并行数、全局预算都在界面上，结果逐条展示。
下载（到 [Releases](https://github.com/xiaoyuzhou21/probevet/releases)
找 `app-v*` 版本，对照 `SHA256SUMS.txt` 校验）：

| 系统 | 下载这个 | 怎么装 |
|---|---|---|
| macOS（Apple Silicon） | `probevet_*_aarch64.dmg` | 打开 dmg，拖进「应用程序」 |
| macOS（Intel） | `probevet_*_x64.dmg` | 同上 |
| Windows | `probevet_*_x64-setup.exe`（或 `.msi`） | 双击安装 |
| Linux（Debian/Ubuntu） | `probevet_*_amd64.deb` | `sudo apt install ./probevet_*.deb` |
| Linux（其他） | `probevet_*_amd64.AppImage` | `chmod +x` 后双击（能用 deb 就用 deb） |

未签名（没买证书）：macOS 第一次打开右键 App → 打开；Windows
SmartScreen 点「更多信息 → 仍要运行」。详见 [app/README.md](app/README.md)。

诚实说明：probevet 的主战场仍是脚本、CI 和 agent，CLI 本体保持
零依赖 Tier 0；桌面版是**可选的** Tauri 壳，执行全部由打包在
App 里的同一份 probevet CLI 完成（不用 shell、argv 数组直达）。
它同样**不是沙箱**：探针以你的身份运行。早期「不做 GUI」的评估
见 [docs/app-assessment.md](docs/app-assessment.md)，其中的攻击面
提醒对桌面版依然成立——只跑你自己配置的探针。

## 许可

MIT。二进制未做代码签名：macOS 可能隔离下载文件
（`xattr -d com.apple.quarantine ./probevet`），Windows SmartScreen 首次
运行可能警告。
