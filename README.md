# WinIsland

[![CI](https://github.com/Angelyeye/winisland/actions/workflows/ci.yml/badge.svg)](https://github.com/Angelyeye/winisland/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-6d8bff.svg)](./LICENSE)
[![GitHub release](https://img.shields.io/github/v/release/Angelyeye/winisland?include_prereleases)](https://github.com/Angelyeye/winisland/releases)

**Windows 上的 AI 编程 Agent 控制岛** — 贴顶、轻快、不抢焦点，一眼看清所有等待处理的事。

WinIsland 把 **Codex**、**Antigravity**、**DeepSeek Harness（DSH）** 的会话状态、审批、提问、计划审阅、用量提醒和「跳回原会话」收进屏幕顶部一枚紧贴边缘的灵动岛里：平时只占一行，悬停即展开；需要你批准或回答时自动展开，点一下就能处理，不必切窗口。

开源 · MIT · 本地优先 · 无账号 · 默认不上传任何对话内容。

![会话面板：审批、提问、会话状态](docs/assets/preview-sessions.png)

## 现在能用什么

> 当前版本 `0.7.1`（公开预览版）。核心链路已跑通并有 278 项自动测试覆盖；UI 与动效对齐 [vibeisland.app](https://vibeisland.app/zh/) 的像素终端风格。内置点击式版本检查、下载与启动安装程序，以及首次使用引导；通知点击跳转、Windows Terminal 精确 tab、无人值守自动更新与代码签名等仍在补齐。

| 能力 | 状态 | 说明 |
|---|---|---|
| 贴顶居中灵动岛（收起态） | ✅ 已实现 | 黑色悬浮胶囊（不贴边）、像素终端字形、状态摘要、彩色状态点、待处理计数 |
| 视觉与动效（对齐 Vibe Island） | ✅ 已实现 | 暖炭黑点阵画布、终端窗格卡片（三色窗点 + `$` 终端块）、自托管 **Departure Mono / Geist Pixel Square / JetBrains Mono**、绿/蓝/橙/青/紫状态色、Terracotta 强调色；弹簧展开、活跃 Tab 填充、品牌光标闪烁、状态点脉冲、卡片入场与 Toast 弹入；像素海岛应用图标与托盘图标 |
| 悬停展开 / 移开收起 / 固定 | ✅ 已实现 | 收起延迟、面板高度、顶部偏移均可在设置中调整 |
| 不抢焦点 / 置顶 / 不占任务栏 | ✅ 已实现 | `WS_EX_NOACTIVATE` + `WS_EX_TOOLWINDOW` + 置顶；输入答案时临时接管焦点，失焦即恢复 |
| 会话卡片（8 种状态） | ✅ 已实现 | 空闲 / 工作中 / 等待批准 / 等待回答 / 等待计划审阅 / 完成 / 出错 / 已中断 |
| 岛内审批（允许一次 / 始终允许 / 拒绝 / 交回客户端） | ✅ 已实现 | 命令折叠、原因、风险提示、拒绝理由反馈；重复投递幂等、断连即清除幽灵卡、重启恢复待处理 |
| 岛内提问（单选 / 多选 / 自填 / 多题向导） | ✅ 已实现 | 答案原样回写；支持延后提问 |
| 计划审阅（Markdown + 反馈） | ✅ 已实现 | 审批 / 拒绝 / 附反馈 / 交回客户端 |
| 完成摘要（安全 Markdown） | ✅ 已实现 | 长回复折叠展开；未读标记 |
| 用量面板与阈值提醒状态机 | ✅ 已实现 | 默认 80%、最多 6 档、100% 必报、重置提醒、每周期一次、重启不重放；**Codex 5h/7d 额度从本地 rollout 自动读取**，**DSH 24h/7d 花费与 token 从本地 cost-tracker 账本自动读取**，**Antigravity 配额通过官方 `agy.exe usage --json` 自动读取** |
| 设置（中/英、面板、显示、提示音、系统通知、减弱动效、开机自启、数据目录） | ✅ 已实现 | 中英双语、跟随系统字体的深色玻璃主题 |
| 托盘 / 单实例 / 日志 / 开机自启 | ✅ 已实现 | 左键托盘切换展开，右键菜单可开数据目录或退出 |
| Agent 集成管理（安装 / 更新 / 卸载 / 状态） | ✅ Codex、Antigravity | 设置页一键管理；保留其他用户 hooks、写前备份、拒绝改写含注释的配置；DSH 按插件流程安装 |
| DSH 插件（事件 + 审批 + 提问 + 延后提问 + 跳回） | ✅ 已实现，58 项自动测试 | `packages/dsh-plugin`；真实 DSH profile 安装验证待做 |
| Codex hooks（状态 + 原生审批往返） | ✅ 已实现，9 项 helper 测试 | 按 Codex Hooks 官方输出契约返回 allow/deny；需在 Codex `/hooks` 中信任 |
| Antigravity hooks（状态 + 只读提问提示） | ✅ 已实现 | Antigravity hooks 不支持回写决策，审批/回答保留在原生端，UI 如实呈现 |
| 自动发现 / 用量采集（Codex rollout、Antigravity 配额、DSH 账本） | ✅ 已实现 | 三个数据源均已完成并真机验证：Codex（5h/7d 额度）、DSH（滚动 24h/7d ¥ 花费、token 与调用次数）、Antigravity（`agy.exe usage --json`，Gemini 5h/7d + Claude/GPT 5h/7d；需 CLI ≥ 1.5.22，单次 10s 硬超时、60s 轮询，失败约 8s 后重试，缺失/未登录静默跳过） |
| 精确跳转（Codex 深链 / DSH 页面定向 / VS Code 系列终端 / Antigravity / 终端回退） | ✅ 已实现，真实 VS Code 宿主与集成终端验证通过 | VS Code 系列集成终端通过 [VS Code 扩展](./packages/vscode-ext/README.md) 回到对应终端：扩展宿主有 `VSCODE_IPC_HOOK_CLI` 时按窗口精确路由，缺失时回退为「先到窗口按 cwd/终端名匹配」；真实 VS Code 1.150 窗口已验证激活、长轮询、收到 target 与 ack，并在打开真实集成终端后验证 `matched by only-terminal; revealing terminal` → ack、实机截屏确认终端面板显示。Windows Terminal / WezTerm / conhost 提供应用级终端激活回退；Windows Terminal 精确 tab 桥待做 |
| Windows 系统通知 Toast | ✅ 已实现 | 新审批/提问/计划、任务完成、出错时发送；可在设置关闭；中英文案跟随语言 |
| 全屏自动隐藏与静默 | ✅ 已实现 | 前台全屏应用时隐藏岛并暂停提示音/自动展开，退出后恢复 |
| 安静时段与 Glance 完成模式 | ✅ 已实现 | 安静时段（可跨午夜）内不响铃、不自动展开、不发通知；Glance 模式下完成只显示淡绿色提示，不响铃/不弹通知 |
| 静默规则 / 归档恢复 / 全局快捷键 / 会话切换器 | ✅ 已实现 | 关键词隐藏并静音（前后端一致）；「已归档」折叠区可恢复卡片；`Ctrl+Alt+I` 展开/收起；`Ctrl+Alt+O` 打开可搜索的快速跳转面板（↑↓ / Enter / Esc） |
| 版本更新检查 / 下载安装 | ✅ 已实现 | 设置 → 关于 → **检查更新**：仅在点击时访问 GitHub Releases `latest` 并跟随 302 得到最新 tag（native-tls/SChannel，不消耗 API 配额）；发现新版时显示 **下载更新 vX** → 流式下载官方安装包（进度事件、大小校验、PE `MZ` 头校验、仅写入 `<data>/updates/`）→ **启动安装程序**（仅允许 updates 目录内的 `WinIsland_*_x64-setup.exe`，启动后应用退出）。无后台自动联网；未签名安装包仍可能触发 SmartScreen 提示 |
| 首次使用引导 | ✅ 已实现 | 空会话页在未检测到任何已接入 Agent 时显示引导文案与白色主按钮 **接入 Agent →**（跳转设置页）；已接入但暂无会话时显示「打开设置」入口 |
| WSL、SSH Remote、Bark、扩展系统、自动更新 | 🚧 路线图 | 见 [ROADMAP.md](./docs/ROADMAP.md) |

<p>
  <img src="docs/assets/preview-pill.png" width="392" alt="收起态灵动岛" />
</p>

<p>
  <img src="docs/assets/preview-usage.png" width="340" alt="用量面板" />
  <img src="docs/assets/preview-settings.png" width="320" alt="设置面板" />
  <img src="docs/assets/preview-integrations.png" width="300" alt="Agent 集成管理" />
  <img src="docs/assets/preview-switcher.png" width="300" alt="会话切换器（Ctrl+Alt+O）" />
  <img src="docs/assets/preview-onboarding.png" width="300" alt="首次使用引导空态" />
</p>

> 截图来自 UI 的演示数据预览（`web/` 的 `Preview` 模式），用于展示组件与布局。

### 视觉与动效：对齐 Vibe Island

从 0.4.0 起，界面采用与 [vibeisland.app](https://vibeisland.app/zh/) 一致的视觉语言（只对齐风格，不复制其代码、图标或素材）：

- **画布与层次**：暖炭黑 `#111111` 点阵背景；收起态是近黑悬浮胶囊，展开态是带三色窗点的终端窗格面板；会话/用量/设置均使用深色半透明卡片与细描边。
- **字体**：品牌、分区标题与标签使用像素风 **Departure Mono / Geist Pixel Square**，正文与代码使用 **JetBrains Mono**（中文回退到系统 UI 字体）。字体随应用自托管打包，离线可用；许可见 [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md) 与 `web/public/fonts/LICENSE-*`。
- **状态色**：沿用 Vibe Island 的语义色板 —— idle 绿 `#4ade80`、working 蓝 `#60a5fa`、审批橙 `#fb923c`、提问青 `#22d3ee`、计划紫 `#c084fc`、error 红 `#f87171`、interrupted 灰；品牌强调色为 Terracotta `#d97757`。
- **动效**：面板与 Toast 使用 `cubic-bezier(.175,.885,.32,1.1)` 弹簧入场；活跃 Tab 有自左向右的填充过渡；品牌 `WINISLAND_` 光标闪烁；working/等待状态点以 Vibe Island 式 `opacity 1 → .4 → 1` 脉冲；卡片逐张入场、按钮悬停轻抬。设置中的「减弱动效」会关闭全部动画。
- 实现位于 [web/src/vibe-theme.css](./web/src/vibe-theme.css)，在原有布局层之上覆盖主题；应用/托盘/网站图标由 `scripts/gen_icons.py` 原创生成像素海岛标识。

## 安装

[GitHub Releases](https://github.com/Angelyeye/winisland/releases) 提供两种 Windows x64 产物（由 `scripts/prepare-release.ps1` / GitHub Actions 生成）：

| 产物 | 说明 |
|---|---|
| `WinIsland_0.7.1_x64-setup.exe` | NSIS 安装器，按当前用户安装，无需管理员权限 |
| `WinIsland-0.7.1-windows-x64-portable.zip` | 便携包，解压即用（`winisland.exe` 与 `winisland-hook.exe` 保持同目录） |

系统要求：Windows 10 22H2+ / Windows 11 x64，WebView2 Runtime（Win11 内置）。
当前为未签名预览版，SmartScreen 可能提示。安装后请按 [用户指南](./docs/USER_GUIDE.md) 在 **设置 → Agent 接入** 中连接 Codex / Antigravity，或按 [DSH 插件说明](./packages/dsh-plugin/README.md) 安装插件。

## 架构一览

```
┌──────────────────────────── WinIsland（Tauri 2 + WebView2）───────────────────────────┐
│  React + TypeScript 界面：灵动岛 / 会话卡片 / 审批 / 提问 / Plan / 用量 / 设置         │
└───────────────▲───────────────────────── Tauri commands + events ────────────────────┘
                │
┌───────────────┴──────────────────── winisland-core（Rust）───────────────────────────┐
│ 协议 v1 · 单一 SessionState reducer · SQLite 持久化 · 用量告警状态机 · Engine        │
│ 本地服务：127.0.0.1 HTTP（64-hex token） + 每用户命名管道（4 字节长度帧）             │
└──────▲──────────────────────────────▲─────────────────────────────────▲──────────────┘
       │ stdin JSON → pipe → stdout 决策 │ HTTP（connection.json）           │ 事件 / 决策
┌──────┴──────────────┐        ┌──────┴──────────────────┐       ┌──────┴───────────────┐
│ winisland-hook.exe  │        │ @winisland/dsh-plugin   │       │ 未来：IDE 扩展 / 终端桥 │
│ Codex / Antigravity │        │ DSH Cordis host+client  │       │ VS Code 扩展（规划）     │
└─────────────────────┘        └─────────────────────────┘       └──────────────────────┘
```

- **单一状态机**：所有 Agent 事件归一化为同一 `Event` 信封，由 `SessionState::apply` 纯函数归约；超时、过期、清理由 `tick` 驱动，全部可单测、无 sleep。
- **审批不丢不重**：`request_id` 幂等；已决记录持久化，helper 重连后可直接拿到原来的决定；helper 断开时立即清理待处理卡，不留幽灵请求。
- **本地且最小暴露**：HTTP 只绑 `127.0.0.1`，随机端口 + 每次启动随机 64-hex token；跨源仅放行回环 / Tauri 来源；请求体 128 KiB 上限；管道帧 256 KiB 上限。
- **Fail-open**：WinIsland 没开、崩溃或超时，Agent 照常运行（Codex 不输出任何决定 → 回原生提示；Antigravity 输出合法的经传 JSON）。

## 仓库结构

```
crates/
  core/       协议、reducer、SQLite、用量告警、engine、适配器、HTTP/命名管道服务（Rust，141 项单测 + 4 ignored 夹具/实机）
  helper/     winisland-hook.exe：Codex / Antigravity hooks 桥（无控制台窗口，fail-open）
  app/        Tauri 2 桌面壳：灵动岛窗口、托盘、单实例、系统通知、全屏隐藏、全局快捷键、安静时段、终端回退、命令、日志（8 项集成测试）
web/          React 19 + TypeScript + Vite + Zustand 界面（中 / 英）；Vibe Island 主题在 src/vibe-theme.css，自托管字体与许可在 public/fonts
packages/
  dsh-plugin/ DeepSeek Harness Cordis 插件（host + relay + web client + 安装生成器，58 项测试）
  vscode-ext/ VS Code 系列「跳回终端」扩展（editor 导航队列长轮询，60 项测试 + VSIX 打包）
docs/         PRD、技术方案、分期计划、参考与许可边界、用户指南
scripts/      gen_icons.py、check.ps1（本地全量检查）、prepare-release.ps1（安装包/便携包）
.github/      CI（windows-latest）与 tag 触发的 Release 构建
```

上游协议与开发细节见 [docs/TECH_DESIGN.md](./docs/TECH_DESIGN.md)；需求见 [docs/PRD.md](./docs/PRD.md)；路线见 [docs/ROADMAP.md](./docs/ROADMAP.md)；参考项目与使用边界见 [docs/REFERENCES.md](./docs/REFERENCES.md)。
用户向文档见 [docs/USER_GUIDE.md](./docs/USER_GUIDE.md)；贡献方式见 [CONTRIBUTING.md](./CONTRIBUTING.md)；问题反馈与安全披露见 [SECURITY.md](./SECURITY.md)；版本记录见 [CHANGELOG.md](./CHANGELOG.md)；第三方归属见 [THIRD_PARTY_NOTICES.md](./THIRD_PARTY_NOTICES.md)。

## 从源码构建

**前置条件**：Windows 10 22H2+ / Windows 11 x64；Rust（stable，MSVC 工具链）；Node.js 20+；WebView2 Runtime（Win11 自带）；Visual Studio Build Tools（C++）。

```powershell
# 1) 前端
cd web
npm install
npm run build

# 2) Rust：主程序 + hook helper
cd ..
cargo build --release -p winisland -p winisland-hook
# 产物：target/release/winisland.exe、target/release/winisland-hook.exe

# 或者一步到位：构建 helper sidecar + Tauri 壳 → NSIS 安装包 + 便携 zip
pwsh scripts/prepare-release.ps1
# 产物在 artifacts/：WinIsland_0.7.1_x64-setup.exe、WinIsland-0.7.1-windows-x64-portable.zip
```

开发调试：

```powershell
# 终端 A：前端热更新
cd web; npm run dev

# 终端 B：Tauri 开发壳（先构建一次 web/dist，或把 tauri.conf.json 的 frontendDist 指向 devUrl）
cargo run -p winisland
```

运行测试：

```powershell
cargo test --workspace          # Rust：协议 / reducer / 存储 / 用量 / 服务 / 适配器 / helper / 集成（160 项，另有 6 个 ignored 夹具/实机/联网测试）
cd packages/dsh-plugin; node --test
cd ../vscode-ext; node --test   # VS Code 跳转扩展（60 项）
# 一次跑完前端构建 + Rust + 插件：pwsh scripts/check.ps1
```

> 首次在全新克隆里直接 `cargo test` 前，需要为 Tauri 的 `externalBin` 准备 helper sidecar（`scripts/check.ps1` 会自动完成）：
> `cargo build -p winisland-hook; New-Item -ItemType Directory -Force crates/app/binaries | Out-Null; Copy-Item target/debug/winisland-hook.exe crates/app/binaries/winisland-hook-x86_64-pc-windows-msvc.exe -Force`

> 说明：`crates/core` 的 SQLite 使用 bundled 静态编译；在很长的含空格工作区路径下若 MSVC 报 D8050，请保留根 `Cargo.toml` 中 `libsqlite3-sys` 的 `debug = false` 覆盖（仓库已内置）。

### 数据位置

- 默认数据目录：`%LOCALAPPDATA%\WinIslandData\`
  - `state.db`：会话、已决请求、用量快照、告警状态、设置
  - `connection.json`：本地服务端口与 token（仅当前用户可读，插件使用）
  - `prefs.json`、`logs/`、`webview/`（WebView2 数据）
- 调试时可设 `WINISLAND_DATA_DIR=<目录>` 隔离数据。

### 本地 API 与诊断

HTTP 仅监听 `127.0.0.1`，除 `/v1/health` 外都需要 `x-winisland-token`（从 `connection.json` 读取）。除事件、决策、快照与既有导航端点外：

- `POST /v1/navigation/request`，body `{ "session_id": "..." }`：请求回到某个会话并返回 `NavigationTarget`（含 `id` / `ipc_hook` / `cwd` 等）。DSH 会话进入 DSH 导航队列；带 VS Code IPC 的编辑器会话进入对应编辑器的导航队列；未知会话返回 404。供外部脚本或其他集成调用。
- `GET /v1/diagnostics`：返回编辑器桥计数器（`editor_polls`、`editor_polls_with_ipc`、`editor_matches`、`navigation_acks`、队列长度、`last_editor_ipc`）。可用来确认编辑器扩展是否真的在轮询、是否收到目标、是否回执；不包含会话内容。

## 接入 Agent

- **DeepSeek Harness**：见 [packages/dsh-plugin/README.md](./packages/dsh-plugin/README.md)。核心步骤：
  ```powershell
  cd packages/dsh-plugin
  node prepare.mjs --dest "C:/WinIslandData/dsh-plugin"
  dsh plugin --profile web add "link:C:/WinIslandData/dsh-plugin"
  # 重启对应 DSH profile
  ```
  插件包会读取 `%LOCALAPPDATA%\WinIslandData\connection.json`，无需手工填 token。审批、普通提问与延后提问可在岛内处理；范围授权、计划审阅与带 `intent` 的问题留在 DSH 原生端；跳回需要 DSH 页面打开。
- **Codex**：打开 **设置 → Agent 接入 → Codex → 安装**，WinIsland 会把托管条目合并进 `$CODEX_HOME/hooks.json`（保留其他 hooks、写前备份），随后在 Codex `/hooks` 或桌面版「设置 → Hooks」中信任条目。支持全部事件映射与 `PermissionRequest` 审批往返。
- **Antigravity**：在 **设置 → Agent 接入 → Antigravity → 安装** 写入 `~/.gemini/config/hooks.json` 的 `winisland-antigravity` 命名定义并重启 Antigravity。Antigravity hooks 不能回写决策，审批与回答继续在 Antigravity 原生界面完成。
- **VS Code / Cursor / Windsurf / Antigravity IDE 集成终端**：安装 `winisland-vscode-0.1.0.vsix`（`code --install-extension winisland-vscode-0.1.0.vsix`）；安装后点击岛上的 **跳转** 会切回对应编辑器窗口的终端。详见 [packages/vscode-ext/README.md](./packages/vscode-ext/README.md)。

## 许可与归属

- WinIsland 自身代码与原创视觉资产：**MIT**（见 [LICENSE](./LICENSE)）。
- 产品行为基准：Vibe Island（闭源，仅作功能/体验对标；不逆向、不复制代码、不使用其品牌与资产）。
- 参考思路：Open Island（GPL-3.0，只借鉴架构与交互思路，不复制代码）。
- 复用与借鉴：岛仔 Daozai（MIT）；DeepSeek Harness 插件的 Cordis 接入结构与协议研究参考了其 MIT 集成（已在 [packages/dsh-plugin/README.md](./packages/dsh-plugin/README.md) 中保留版权与许可声明）。DeepSeek Harness 自身为独立项目，WinIsland 与各 Agent 厂商无关联。

> WinIsland 为暂定代号；对外品牌与图标均为原创设计。
