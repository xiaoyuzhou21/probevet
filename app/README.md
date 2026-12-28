# probevet 桌面版（探针配置 / 运行 / 展示）

给不用命令行的人准备的 probevet：双击打开，填一条命令（或贴
一整批 JSONL 探针规格），点运行——超时、输出上限、并行数、
全局预算都在界面上，结果逐条展示状态、耗时和输出。

它没有自己实现执行引擎：桌面版是壳，配置交给打包在 App 里的
probevet CLI（sidecar）跑 `probevet run/batch --json`，界面展示
结果。所以边界与 CLI 完全一致：

- **有界执行，不是沙箱**（Tier 0）：探针以你的身份运行，没有
  文件/网络隔离；封的是挂死、输出洪泛和预算耗尽。界面上也
  明说了，别拿它跑真正不可信的程序指望隔离；
- 不用 shell：命令在界面里拆成 argv 数组直接执行；
- 本地运行，不上传。退出码语义见仓库根 README。

> 诚实标注：界面逻辑与 sidecar 调用在 CI 三平台构建验证；
> 作者本机无桌面环境，未做真机点击验证。

## 下载安装（中文在前）

到 [Releases](https://github.com/xiaoyuzhou21/probevet/releases)
找 `app-v*` 版本：

| 系统 | 下载这个 | 怎么装 |
|---|---|---|
| macOS（Apple Silicon） | `probevet_*_aarch64.dmg` | 打开 dmg，把 probevet 拖进「应用程序」 |
| macOS（Intel） | `probevet_*_x64.dmg` | 同上 |
| Windows | `probevet_*_x64-setup.exe`（或 `.msi`） | 双击安装 |
| Linux（Debian/Ubuntu） | `probevet_*_amd64.deb` | `sudo apt install ./probevet_*.deb` |
| Linux（其他） | `probevet_*_amd64.AppImage` | `chmod +x` 后双击（体积大，能用 deb 就用 deb） |

下载后对照同页 `SHA256SUMS.txt` 校验。

## 未签名，先说清楚

没买代码签名证书：macOS 只做 ad-hoc 签名、未公证，第一次打开
被 Gatekeeper 拦时 **右键 App → 打开 → 再点「打开」**（或到
「系统设置 → 隐私与安全性」点「仍要打开」）；Windows SmartScreen
弹「Windows 已保护你的电脑」时点 **「更多信息」→「仍要运行」**。
只需要做一次。被系统拦不等于有毒，但请只从本仓库 Release 下载
并核对 SHA256。

## English

Desktop probe runner: configure a single probe or a JSONL batch,
run it through the bundled CLI sidecar (timeout + process-group
kill, output caps, global budget), see per-probe results. Tier 0
bounded execution, not a sandbox. Unsigned build — see the Chinese
section above for first-open steps and the download table.
