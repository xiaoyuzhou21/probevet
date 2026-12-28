# 打包 App 评估 / Packaged-app assessment

结论：**不做 GUI App（含 Tauri 样板）**，以 CLI + 库 + MCP + 离线演示页交付。

理由：

1. **用户形态不对**：probevet 的调用方是脚本、CI 和 AI agent，输入是
   JSONL 规格/argv，输出是确定性日志/JSON/退出码。没有需要可视化交互的
   工作流；GUI 只会把同一套参数换个表单。
2. **攻击面**：GUI 的核心动作是「启动任意外部命令」。桌面壳（webview +
   IPC）为此引入一整层可被注入的表面，与 Tier0「无 shell、argv 数组、
   环境白名单」的收窄设计相悖。
3. **依赖与体积**：Tauri 壳引入数十个 crate 与系统 webview 依赖，直接
   破坏零依赖、约 561 KiB 单二进制的定位，也让五平台 Release 的审计面
   膨胀一个数量级。
4. **可安装性已覆盖**：install.sh / install.ps1 一键安装（校验 SHA256）、
   五平台 Release 压缩包、AI 一句话安装（llms.txt），路人可直接装；
   离线演示页 `probevet-demo.html`（中文默认、English 切换）承担「先看
   懂再装」的角色，不需要常驻 App。

若未来出现真实的交互式需求（如批量探针结果的可视化 diff 浏览器），
优先做只读的本地 HTML 报告生成（`batch --json` 的下游），而不是能启动
命令的 GUI。
