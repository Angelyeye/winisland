# Windows 版 Vibe Island — 技术方案

| 字段 | 内容 |
|---|---|
| 版本 | v0.1（草案） |
| 日期 | 2026-12-14 |
| 关联文档 | [PRD](./PRD.md)、[分期计划](./ROADMAP.md) |

## 0. 结论摘要

- **默认技术栈**：Rust 核心 + **Tauri 2（WebView2）+ React/TypeScript** 前端。理由是 1:1 UI 与动效的还原速度最快，Markdown/代码高亮/动画生态成熟；Rust 负责所有系统集成。
- **备选**：Rust + egui/eframe（Daozai 同款，内存更小、单 exe；代价是富文本/动效/中文 IME 成本更高）。Phase 0 用 spike 结果拍板。
- **一个 Core + 三类适配面**：`.exe` hook helper、DSH 的 Cordis 插件、IDE 扩展；统一发往本地事件总线。
- **核心状态机唯一**：所有 Agent 事件归一化为同一事件 schema，由单一 reducer 产生会话状态。
- **本地优先**：所有 IPC 仅本机；不向任何服务器上传对话内容。
- **合规**：不复制 Open Island（GPL-3.0）代码；可借鉴 Daozai（MIT）并保留声明；Vibe Island 仅作行为基准，不逆向、不使用其资产。

## 1. 约束与目标

- Windows 10 22H2+ / Windows 11 x64；Per-Monitor DPI V2。
- 仅支持 Codex、Antigravity、DeepSeek Harness；其他 Agent 通过统一适配器接口预留。
- 关键体验：无边框、贴顶居中的顶部灵动岛，不抢焦点、悬停展开、流畅动画、岛内审批/回答、精确跳转。
- 可靠性：hook fail-open；审批不丢、不重复；重启可恢复。
- 性能：空闲 CPU < 1%，常驻内存目标 < 150 MB（Tauri）/ < 80 MB（egui）。

## 2. 架构总览

```
+---------------------------------------------------------+
|  UI：Tauri 2 + WebView2 (React + TypeScript)            |
|  island overlay | cards | settings | onboarding | tray  |
+---------------------------┬-----------------------------+
                            | Tauri IPC / events
+---------------------------▼-----------------------------+
|  Core (Rust, tokio)                                     |
|  event bus | SessionState reducer | store (SQLite)      |
|  usage | jump | notify | sound | adapter registry      |
+---▲──────────────▲────────────────▲──────────────▲------+
    | named pipe   | local HTTP     | HTTP/WS       | UIA / CLI
+---┴-----------+ +-┴-----------+ +--┴---------+ +--┴-------------+
| winisland-    | | DSH plugin  | | VS Code    | | Terminal       |
| hook.exe      | | (Cordis)    | | extension  | | bridges        |
+---▲-----------+ +--▲----------+ +------------+ +--▲-------------+
    | hooks          | plugin events                  |
 Codex / Antigravity  DeepSeek Harness        Windows Terminal /
                                              WezTerm / conhost …
```

## 3. 技术选型决策（ADR）

| ADR | 决策 | 备选 | 理由 |
|---|---|---|---|
| ADR-001 | UI：Tauri 2 + WebView2 + React + TS + Zustand + Motion | egui；WPF；Electron | Figma/CSS 级还原、Markdown/高亮/diff 现成、动画易做；不选 Electron（体积/内存） |
| ADR-002 | 核心与系统集成：Rust + tokio + windows crate | C#/.NET | 单二进制、性能、与 Tauri 同语言；Windows API 覆盖全 |
| ADR-003 | Hook helper：独立 Rust exe（GUI 子系统） | Node 脚本 | 启动快、无控制台窗口、分发简单、可 fail-open |
| ADR-004 | exe↔core：命名管道；JS 插件↔core：127.0.0.1 HTTP + token | 全部 WebSocket | exe 低开销且可控 ACL；JS 插件跨语言方便、Daozai 已验证 |
| ADR-005 | 存储：SQLite（rusqlite/sqlx）+ JSON 设置 | 仅 JSON | 结构化查询、迁移、用量历史 |
| ADR-006 | 分发：Velopack（或 MSIX 后期）+ Authenticode 签名 | NSIS 自建 | 自动更新、差分、签名信任 |
| ADR-007 | 参考许可：不复制 GPL 代码；MIT 可复用并保留声明 | — | 合规；Open Island 只读思路 |
| ADR-008 | 品牌：自起名称与视觉资产 | — | 避免商标/版权风险 |

## 4. 进程与模块

### 4.1 Island App（Tauri）

- `island` 窗口：顶部 stage 窗口，承载贴顶居中的灵动岛（见 §7）。
- `settings` 窗口：普通可激活窗口，Fluent/Win11 风格。
- Tray：托盘图标与菜单（打开设置、显示面板、静音、用量、退出）。
- 单实例：命名互斥量（`tauri-plugin-single-instance`）。
- 前端页面：Island 面板、设置、向导、诊断。

### 4.2 Core（Rust）

- `protocol`：消息信封、版本、序列化（serde）。
- `bus`：tokio mpsc 广播事件；按 source/session 过滤。
- `state`：`SessionState.apply(event)` 纯函数 reducer；单元测试覆盖。
- `store`：SQLite 持久化（sessions / requests / usage_snapshots / settings）。
- `adapters`：codex / antigravity / dsh 的检测、安装、健康检查、用量读取。
- `usage`：定时刷新 + 手动刷新 + 阈值告警状态机。
- `jump`：解析会话 → 目标窗口/终端 → 调用 bridge。
- `notify` / `sound`：Toast、音效队列、静音规则。
- `diagnostics`：日志、脱敏、导出 zip。

### 4.3 winisland-hook.exe

- 被 Codex / Antigravity 的 hook 配置调用：`winisland-hook.exe --source codex --event <kind>`；从 stdin 读 JSON（按 Agent 的 hook 约定），写 stdout 决策（按约定）。
- 无控制台窗口（`#![windows_subsystem = "windows"]`），启动 < 50 ms；默认 2 s 连接超时；未连上/出错时按各 Agent 的 fail-open 约定返回（退出码 0，不阻塞）。
- 额外采集：当前进程的环境变量子集（`WT_SESSION`、`WT_PROFILE_ID`、`TERM_PROGRAM`、`VSCODE_IPC_HOOK_CLI`、`CODEX_HOME` 等）、pid、父进程链、cwd、timestamp，放进 `meta`。
- 等待决定模式：连接后发送事件并等待 decision 行；最大等待时间按 Agent hook 配置（如 Codex 的 hooks 允许阻塞时，设置 600–3600 s；协议不支持阻塞时只做通知）。

### 4.4 DSH Cordis 插件（TypeScript，MIT 参考）

- 借鉴 Daozai `integrations/deepseek-harness`（MIT）的结构：host 插件 + Web 客户端插件 + `connection.json`。
- 描述见 §8.3。

### 4.5 IDE 扩展（TypeScript）

- VS Code / Cursor / Windsurf / Antigravity IDE：注册命令与本地桥；跟踪 `window.terminals`、`onDidOpenTerminal`、`terminal.processId`，把 terminal 与 session 关联。
- 供岛调用“聚焦终端”：`terminal.show()`；通过 `vscode://` 或本机 socket 通信。

### 4.6 Terminal bridges

- Windows Terminal、WezTerm、conhost 等；见 §8.4。

## 5. 本地通信协议

### 5.1 传输

- **命名管道（exe）**：`\\.\pipe\winisland-<userSidHash>`。4 字节小端长度 + UTF-8 JSON；单帧上限 256 KiB；管道 ACL 只允许当前用户；服务端用 `GetNamedPipeClientProcessId` 校验客户端 PID。
- **本机 HTTP（JS 插件）**：只绑 `127.0.0.1`，随机端口 + 随机 route，每次安装生成 64 位 hex token；校验 Host/Origin；帧上限 128 KiB；读超时 750 ms（与 Daozai 的 DSH 传输一致）。
- 所有连接只在本机；不开放局域网。

### 5.2 事件信封（归一化）

```json
{
  "v": 1,
  "type": "event",
  "source": "codex | antigravity | dsh",
  "kind": "session_start | prompt | tool_start | tool_end | approval_request | question | plan | turn_end | session_end | error",
  "session_id": "sess_abc123",
  "turn_id": "turn_1",
  "request_id": "req_...",
  "ts": 1765000000000,
  "cwd": "C:/repo",
  "title": "fix auth bug",
  "text": "…",
  "tool": { "name": "Bash", "input": { "command": "npm test" } },
  "meta": { "model": "gpt-5-codex", "effort": "high", "pid": 1234, "env": { "WT_SESSION": "{guid}" } }
}
```

### 5.3 决策回执

```json
{
  "v": 1,
  "type": "decision",
  "request_id": "req_...",
  "decision": "allow_once | allow_always | deny | answer | return_to_client",
  "answers": [ { "question_id": "q1", "answer": "…" } ],
  "reason": "optional user feedback"
}
```

### 5.4 规则

- **幂等**：`request_id` 去重；重复投递返回同一结果。
- **顺序**：每会话事件按序处理；决策可乱序到达但按 request 归属。
- **超时**：pending 有 TTL；hook 断开/超时 → 卡片标记“已失效”并清除；Agent 取消 → 立即清除且不发声。
- **重启恢复**：pending 写入 SQLite；helper 重连后用同一 `request_id` 重新挂号等待；若 helper 已退出则只清理 UI。
- **版本协商**：`v` 字段；未知字段忽略；服务端拒绝不支持的版本。

## 6. 会话模型与状态机

### 6.1 状态

- `idle`（等待输入）、`working`（思考/工具）、`waiting_approval`、`waiting_question`、`waiting_plan`、`done`、`error`、`interrupted`。
- 状态转移：由事件驱动；同一会话允许 `working ↔ waiting_*` 循环；`turn_end` → `idle` 或 `done`（按是否带完成回复/是否未读）。
- 超时（参考 Vibe Island）：工作中连续 4 h 无事件 → 回退 `idle`；`idle` 超过清理时间（默认 2 h，可设 30 min–24 h / 关闭）→ 移除卡片。
- 合并：同一 Agent 的 hook 与 transcript 两路事件用 `session_id` 去重；同一 session 在 hook 与文件里出现取并集。

### 6.2 关键实体（SQLite 草图）

```sql
sessions(id TEXT PK, agent TEXT, title TEXT, cwd TEXT, repo TEXT, branch TEXT,
         model TEXT, effort TEXT, status TEXT, pid INTEGER, terminal TEXT,
         unread INTEGER, archived INTEGER, started_at INTEGER, updated_at INTEGER,
         last_event_at INTEGER, meta_json TEXT)

requests(id TEXT PK, session_id TEXT, kind TEXT, payload_json TEXT, status TEXT,
         created_at INTEGER, expires_at INTEGER, response_json TEXT)

usage_snapshots(provider TEXT, account TEXT, window_label TEXT, used_percent REAL,
                resets_at INTEGER, raw_json TEXT, fetched_at INTEGER, ttl INTEGER,
                PRIMARY KEY(provider, account, window_label, fetched_at))
```

### 6.3 数据保留

- 事件日志环形缓冲（用于诊断，默认仅存最近 1000 条，脱敏）。
- 用量快照保留 30 天；pending 请求过期即清。

## 7. Windows 外壳实现（重点）

### 7.1 窗口策略（需 Spike S1 验证）

- **形态定位**：灵动岛始终贴靠屏幕顶部并保持水平居中；收起态为紧凑岛体，展开时自岛体向下延展为卡片面板，不做成脱离屏幕顶边的悬浮胶囊。
- **方案 A（推荐先试）：固定 stage 窗口 + CSS 动画**。一个横跨目标显示器顶部区域的无边框透明窗口（如 1000×620 DIP），岛体在 WebView 内用 CSS transform 做展开/收起。空区域命中穿透。优点：窗口不 resize，动画稳。
- **方案 B（Daozai 路线）：窗口尺寸跟随岛体**。收起时窗口 = 紧凑岛体大小；展开时 resize 到面板大小。优点：命中测试天然正确；需验证 WebView2 resize 的帧率。
- 两个方案都要：`WS_POPUP`、`WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST`（必要时 `WS_EX_LAYERED`）。
- 方案 A 的命中测试：subclass WndProc，`WM_NCHITTEST` 对岛体矩形返回 `HTCLIENT`，其余 `HTTRANSPARENT`；或使用 `set_ignore_cursor_events` + 轮询 `GetCursorPos`。WebView2 子窗口可能绕过父窗口 hit-test，需实测后决定是否用 native 命中层或切换方案 B。

### 7.2 关键 Windows API

| 目的 | API |
|---|---|
| 圆角/材质 | `DwmSetWindowAttribute(DWMWA_WINDOW_CORNER_PREFERENCE)`, `DWMWA_SYSTEMBACKDROP_TYPE`（Acrylic/Mica，Win11）；Win10 回退 `SetWindowCompositionAttribute` |
| 深色标题/边框 | `DWMWA_USE_IMMERSIVE_DARK_MODE` |
| 不抢焦点 | `WS_EX_NOACTIVATE`；`WM_MOUSEACTIVATE → MA_NOACTIVATE`；`SetWindowPos(..., SWP_NOACTIVATE)` |
| 置顶 | `SetWindowPos(HWND_TOPMOST, ...)`；在 `WM_WINDOWPOSCHANGING` 与全屏切换后重断言 |
| 多屏/DPI | manifest PerMonitorV2；`GetDpiForWindow`；`WM_DPICHANGED`；`EnumDisplayMonitors` |
| 全屏/专注 | `SHQueryUserNotificationState`（QUNS_*）；前台窗口矩形 == 显示器矩形判定 |
| 锁屏/睡眠 | `WTSRegisterSessionNotification`（`WM_WTSSESSION_CHANGE`）；`WM_POWERBROADCAST` |
| 截图隐藏 | `SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)`（Win10 2004+） |
| 前台激活 | `AllowSetForegroundWindow`、`SetForegroundWindow`、`AttachThreadInput` 降级；最小化用 `ShowWindow(SW_RESTORE)` |
| UI Automation | `IUIAutomation`（`CUIAutomation8`）读终端 tab/pane 结构 |
| 端口 | `GetExtendedTcpTable`（iphlpapi） |

### 7.3 焦点与输入

- 展开、点击按钮、悬停都不激活窗口（保持 `WS_EX_NOACTIVATE`）。
- 需要输入文字（自填答案/反馈）时：临时打开一个小型可激活的输入弹层（或临时移除 NOACTIVATE 并记录原前台窗口，提交后恢复）。
- 全局快捷键用 `RegisterHotKey`；卡片快捷键只在存在待处理请求时注册，无请求时不占用系统/前台 App 的快捷键（Vibe Island 同款原则）。
- 中文 IME：确保 WebView2 输入体验正常；若用 egui 需重点测试 IME。

### 7.4 全屏、任务栏与多屏

- 全屏检测：前景窗口边框为空且矩形覆盖所在显示器 → 隐藏岛体；退出后恢复。
- `QUNS_BUSY / QUNS_PRESENTATION_MODE / QUNS_RUNNING_D3D_FULL_SCREEN` 等状态触发静默。
- 任务栏自动隐藏：岛体位置避开屏幕边缘（或偏移可调）。
- 显示变化（`WM_DISPLAYCHANGE`、`WM_SETTINGCHANGE`）时重新计算位置/DPI。

### 7.5 动画与材质

- 展开/收起：CSS spring（WAAPI / Motion）；卡片 stagger 20–30 ms；状态过渡 120–200 ms。
- “减弱动态效果”：读取 `SPI_GETCLIENTAREAANIMATION`，并允许设置里覆盖；减弱时只做淡入淡出。
- 玻璃：Win11 用 Acrylic/Mica；透明 WebView2 背景与 DWM backdrop 是否能共存需 spike；否则用自绘半透明深色 + 噪声纹理。
- 目标：60/120/144 Hz 不撕裂；不在每帧做窗口 resize；所有动画可被中断且状态正确。

## 8. 三个 Agent 的适配器

### 8.0 适配器接口（Rust trait 草图）

```rust
trait AgentAdapter {
  fn id(&self) -> AgentId;
  fn detect(&self) -> Detection;          // 安装、版本、配置目录
  fn install(&self) -> Result<()>;        // hooks / plugin
  fn uninstall(&self) -> Result<()>;
  fn health(&self) -> HookHealth;
  async fn usage(&self) -> UsageSnapshot;
  async fn jump(&self, target: &SessionRef) -> JumpResult;
}
```

### 8.1 Codex

**安装/发现**

- 配置目录：`%USERPROFILE%/.codex/` 或 `%CODEX_HOME%`。
- `hooks.json`（Codex 新版 hook 配置；Daozai 文档给出路径 `%USERPROFILE%/.codex/hooks.json`，并提示在桌面版「设置 → Hooks」或 CLI `/hooks` 中信任）。写入采用“合并 + 托管标记 + 保留用户条目 + 原子写 + 备份”。
- 事件集（需按 Codex 文档核对）：`UserPromptSubmit`、`PermissionRequest`、`PreToolUse`、`PostToolUse`、`PreModelRequest`、`Stop`、`Interrupt`、`SessionEnd`。Daozai 的 hook-only 版用前 6 个即可展示状态；我们要审批往返则需要 `PermissionRequest` 的阻塞格式。
- 会话发现：`%USERPROFILE%/.codex/sessions/**/rollout-*.jsonl` 增量读取（`notify` 文件监听 + 轮询兜底）；解析标题、模型、token/用量窗口、子代理。
- 注意共享后台：Codex 0.157+ 由共享后台服务运行 hooks，可能无法从 hook 进程环境判断宿主 App（Open Island 文档提到）；需要结合 process/窗口关联。

**桌面版 / app-server（P1）**

- 借鉴 Open Island：起 `codex app-server` 子进程，JSON-RPC over stdio：`thread/started`、`turn/started`、`turn/completed`、`thread/closed`；点击用 `codex://threads/<id>` 深链。
- Daozai 的共享桌面方案：Codex 桌面端通过 `CODEX_CLI_PATH` 改为 `daozai-codex-adapter.exe`，适配器与岛共享本机 App Server（`ws://127.0.0.1:<port>` + token 文件），可处理共享会话的审批/答题。我们可做自己的 adapter 或直连 app-server；Phase 0 验证 Windows 上的可用性。
- 审批/答题：仅共享会话支持“单次命令/文件操作审批”和选项/自填答题；范围授权与密文问题需回原会话。我们要争取做到 Vibe Island 同级的原生选项对齐，做不到的明确标注“回原端处理”。

**跳转**：Desktop 用深链；CLI 走终端桥。

### 8.2 Antigravity

- 形态：Antigravity Desktop、IDE、CLI（`agy`）；Windows 上是否全部可用需实测。
- Hook：参考 Open Island v1.4.0——统一走 `~/.gemini/config/hooks.json` 下的自有命名条目（如 `winisland-antigravity`），只管理该条目，保留其他 hooks；遇到 HuJSON 注释/尾逗号或已自定义的托管项时拒绝覆盖并提示。Windows 路径按 Gemini 配置目录约定：`%USERPROFILE%/.gemini/config/hooks.json`（待验证）。
- 事件：会话生命周期、步骤、工具/失败/跳过、待确认 MCP 工具名、ask_question、计划等（以实际 payload 为准）。
- 审批/问答：Open Island 目前 `ask_question` 只读；Vibe Island 已可双向。Phase 0 需实测协议；若不可行，先提供只读提醒 + 跳原端。
- 用量：读取登录态额度（Desktop/CLI 共用登录；多账号），显示模型/思考档/速度（可得时）。
- 跳转：CLI → 终端；IDE → IDE；Desktop 仅应用级激活（Open Island 说 Antigravity 目前没有按会话 ID 的 deep link）。

### 8.3 DeepSeek Harness（DSH）

- 协议参考：Daozai `integrations/deepseek-harness`（MIT）。
- 形态：Cordis host 插件（`name`, `inject: ["agents","userQuestions"]`, `apply(ctx)`）+ Web 客户端插件（`package.json` 的 `dsh.client`，`platform: "web"`，`inject: ["@deepseek-ai/dsh-client-ui-workspace"]`）+ `cordis.patch.yml`（`dsh.bundle.patch`）。
- 订阅：`ctx.on("session/event", (session, event) => {…}, { global: true })`；事件 `turn/start`、`assistant/message`、`tool/call`、`tool/result`、`turn/end`；`session.header.cwd`；`session.header.origin === "subagent"` 用于过滤子会话（root only）。
- 审批：`ctx.on("approval/request", async (req, next) => {…}, { prepend: true })`；返回 `allowed-once` / `rejected` / `cancelled`，否则 `next()`。Req 含 `toolName`、`callId`、`reason`、`signal`、`agent.session`。
- 提问：`ctx.on("user-questions/request", async (req, next) => {…})` → `{ answers }`；延后提问：`ctx.get("userQuestions").continued(agent)` 轮询 + `.answer(agent, callId, { answers })`。
- 本地传输：`connection.json` 存 `{host, port, route}`；host 必须 `127.0.0.1`；64-hex token；JSON line ≤ 128 KiB；750 ms 超时；请求方法参考：`status_update`、`poll_decision`、`status_clear`、`complete`、`poll_open`、`ack_open`。
- 导航：Web 客户端插件长轮询本地端点，收到 `open` 后切到会话并 `ack_open`；保证一次请求只被一个页面认领。DSH Desktop 用 `desktop` profile。
- 安装：设置 → 消息提醒 → 本机通知来源添加来源，拿到凭据文件；`node prepare.mjs …` 生成接入包；`dsh plugin --profile web add link:<dir>`；重启 profile。我们要把它做成“一键安装/升级/卸载”，并跟踪 DSH 更新后的插件重载。
- 限制（要如实呈现）：DSH 侧无子 Agent 嵌套；范围授权/计划审阅在 DSH 内处理；跳转要求 Harness 页面打开；用量读取需确认 DSH 是否暴露 ledger 服务（否则只显示会话 token 估算/不显示）。

### 8.4 跳转桥

| 目标 | 方案 | 置信度 |
|---|---|---|
| Windows Terminal | `WT_SESSION` 环境变量关联会话；UI Automation 找 TabItem；或 `wt -w <id> focus-tab -t <n>`；辅助：hook 进程 `SetConsoleTitleW` 给 tab 加标记（需验证 WT 是否允许） | 需 spike |
| VS Code / Cursor / Windsurf / Antigravity IDE | 自研扩展：`terminal.processId` + 名称/标题；`terminal.show()` | 高 |
| WezTerm | `wezterm cli list --format json` → 匹配 cwd/title → `wezterm cli activate-pane --pane-id` | 高 |
| conhost | 按窗口标题 `FindWindow` + `SetForegroundWindow` | 中 |
| Codex Desktop | `codex://threads/<id>` | 高（需验证 Windows） |
| Antigravity Desktop | 应用激活；deep link 待确认 | 中 |
| DSH（Web/Desktop） | 插件 navigation client（`poll_open`/`ack_open`） | 高（Daozai 已跑通） |

**通用**：跳转前保存前台窗口；`SetForegroundWindow` 失败时用 `AttachThreadInput` / 模拟 Alt 键降级；跨虚拟桌面用 `IVirtualDesktopManager`；最小化先恢复。注意 UIPI：非提权程序无法控制提权终端，UI 需提示。

## 9. 用量服务

- **Codex**：读 rollout JSONL 的 rate-limit/token 信息；账号文件；5h/7d 窗口与重置时间；多账号/多配置目录。
- **Antigravity**：读本机登录的配额（Desktop 与 CLI 共用登录）；多账号。
- **DSH**：优先读 Harness 的本地用量/成本账本（Phase 0 调研是否可通过服务接口拿）；否则用会话 token × 公开价格表（models.dev/LiteLLM 下载）估算，并明确标注“估算”。
- 刷新策略：事件驱动 + 定时（如 60 s，可配）；失败保留旧值但标“过期”；失败重试退避。
- 告警状态机：每 provider/账号/窗口记录已触发阈值；默认 80%；最多 6 档（10–95%）；100% 必报；重置时报告；重启不重放；锁屏/休眠延后。
- 展示：顶栏条、悬停详情、收起时显示、托盘图标（可选）。

## 10. 通知与声音

- Toast：WinRT `ToastNotificationManager`（AppUserModelID）或 Tauri notification 插件；点击回调聚焦对应会话（可选）。
- 声音：`cpal`/`kira` 播放原创 8-bit 音频（预渲染 OGG/WAV）；共享模式，不独占；监听默认设备变化（`IMMNotificationClient`）；支持自定义音效与系统音效；快速静音。
- 静默：静音时段、Focus Assist（`SHQueryUserNotificationState`）、全屏、锁屏、睡眠；进入时静默并挂起轮询。
- Glance 模式：完成时只显示淡绿圆点（不展开）。

## 11. 存储、日志、诊断

- 目录：`%LOCALAPPDATA%/WinIslandData/`（`settings.json`、`state.db`、`logs/`、`cache/`）。
- 日志：tracing 滚动文件（10 MB × 5）；默认不含对话正文/路径之外的敏感数据；导出时脱敏。
- 诊断导出：zip（版本、系统、DPI/显示器、adapter 健康、最近事件摘要、错误日志、脱敏配置）。

## 12. 安全与隐私

- 全部本地；无账号；默认无遥测（可在设置中显式开启）。
- 外联仅限：provider 用量 API、更新检查、可选 Bark、可选公开重置卡数据、公开价格表。
- 凭据：Windows Credential Manager / DPAPI；DSH token 文件 ACL 当前用户；不写日志。
- IPC：见 §5；管道 ACL + PID 校验；HTTP 只绑 loopback + token + Origin 检查 + 大小限制。
- WebView：CSP；禁止远程导航；Markdown 用 `rehype-sanitize` / 禁止原始 HTML；外链默认浏览器打开并确认。
- 构建：Authenticode 签所有 exe/dll；更新包签名校验；依赖审计（`cargo audit`、`npm audit`）。

## 13. 性能预算

| 指标 | 目标 |
|---|---|
| 空闲 CPU（4 核 Win11） | < 1% |
| 常驻内存 | Tauri < 150 MB；egui < 80 MB |
| 展开动画 | 60 fps（120/144 Hz 尽量满帧） |
| 事件 → UI | < 200 ms |
| hook 额外开销 | 典型 < 100 ms（不含人工审批等待） |
| 冷启动 | < 1.5 s |
| 并发 | 10 会话 / 200 事件每分钟无压力 |

## 14. 打包、更新、签名

- 安装：Velopack 安装器（每用户安装，避免 UAC）；免安装 zip 可选；后续 MSIX。
- 更新：Velopack 增量更新 + 签名清单；稳定/测试通道；应用内“检查更新/自动更新”。
- 签名：OV/EV 代码签名证书；SmartScreen 声誉需积累；未签名绝不发布正式版。
- 卸载：移除 hooks/扩展/自启，保留用户数据直到用户确认删除。

## 15. 测试策略

- **单元**：reducer 状态机、协议编解码、告警、路径/TOML/JSON 合并。
- **契约**：为 Codex / Antigravity / DSH 录制脱敏事件 fixture，回放断言；每个 adapter 有契约测试。
- **端到端**：真实 Agent 安装 smoke（nightly）；真机 + 10 个并发会话。
- **UI**：Playwright 截图对比；DPI 100/125/150/200；双屏；全屏；减弱动画；中文 IME。
- **稳定性**：24 h 浸泡；挂起/唤醒；锁屏；断网；kill -9 重启；20 并发审批。
- **兼容矩阵**：Win10 22H2、Win11 23H2、Win11 24H2；Codex 最近两个版本；Antigravity 最新；DSH 最新。

## 16. 仓库结构建议

```
README.md
docs/ (PRD.md, TECH_DESIGN.md, ROADMAP.md)
crates/
  core/       # 协议、reducer、store、usage、diagnostics
  platform/   # windows shell、dpi、uia、wts、sound
  helper/     # winisland-hook.exe
  app/        # Tauri 入口、commands、tray
web/          # React + TS UI
packages/
  dsh-plugin/ # Cordis host + web client plugin
  vscode-ext/ # IDE 跳转桥
tests/fixtures/, tests/e2e/
scripts/
```

## 17. 技术风险与 Spike 清单

| Spike | 问题 | 通过标准 | 截止 |
|---|---|---|---|
| S1 灵动岛外壳 | 贴顶居中的透明 stage + 不抢焦点 + 命中测试 + 混合 DPI + 动效 | 100/150% 双屏可用；焦点不被抢；展开 60 fps | W1 |
| S2 DSH 往返 | Cordis 插件在 DSH Web/Desktop 拦截审批+提问并回写 | 真实审批通过；提问回答生效；断连回退原生 | W2 |
| S3 Codex 往返 | CLI hooks 阻塞审批 + rollout 解析；Desktop app-server | 至少一条路径审批往返成功；标题/用量可读 | W2 |
| S4 终端跳转 | WT 定位 tab；VS Code 扩展聚焦 | 多 tab/多窗口可定位；失败有降级 | W2 |
| S5 Antigravity | hook 路径/事件/双向能力 | 状态可见；审批可行性结论 | W3 |

> 任一 Spike 失败的应对：S1 → 换 egui/WPF 或方案 B；S2 → DSH 先只做状态+完成（回退原生审批）；S3 → 先只做通知+跳转；S4 → 接受应用级激活并明确说明。
