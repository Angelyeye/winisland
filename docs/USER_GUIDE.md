# WinIsland 用户指南

WinIsland 是 Windows 上的 AI 编程 Agent 控制岛：贴靠屏幕顶部、平时只占一行，
悬停展开为面板。它把 **Codex**、**Antigravity**、**DeepSeek Harness** 的会话、
审批、提问、计划审阅、用量与跳转集中到一处，不抢你的焦点。

- 系统要求：Windows 10 22H2 及以上 / Windows 11 x64；WebView2 Runtime（Win11 已内置）。
- 默认数据目录：`%LOCALAPPDATA%\WinIslandData\`。

## 1. 安装与启动

发布页提供两种产物（名称随版本变化）：

| 产物 | 说明 |
|---|---|
| `WinIsland_0.7.0_x64-setup.exe` | NSIS 安装器，按当前用户安装，不需要管理员权限 |
| `WinIsland_0.7.0-windows-x64-portable.zip` | 便携包，解压后运行 `WinIsland.exe` |

便携包内必须让 `winisland.exe` 与 `winisland-hook.exe` 保持在同一目录
（安装 hooks 时要用后者）。首次启动后，屏幕顶部中央会出现一枚小岛，系统托盘
会出现 WinIsland 图标。应用为单实例：再次启动会唤起已运行的实例。

## 2. 接入 Agent

打开岛 → 展开面板 → **设置 → Agent 接入**。WinIsland 会自动检测本机安装的
Codex、Antigravity 与 DeepSeek Harness，并显示每个 Agent 的能力与安装状态。

### Codex（状态 + 审批往返 + 用量）

1. 在集成卡片上点 **安装**。WinIsland 会把托管条目合并进
   `%CODEX_HOME%\hooks.json`（默认 `%USERPROFILE%\.codex\hooks.json`），
   只新增自己的 `winisland-hook.exe --source codex` 处理器，保留你原有的
   其他 hooks，并在改动前把旧文件备份为 `hooks.json.winisland.bak`。
2. 打开 Codex 的 `/hooks`（桌面版在 **设置 → Hooks**），检查并**信任**
   WinIsland 的条目。Codex 要求用户明确信任新 hooks 后才会运行。
3. 在 Codex 中开始任务。会话会出现在岛上；当 Codex 请求审批时，岛内审批卡
   出现，点 **允许一次** 或 **拒绝**（可附理由）即可把决定送回 Codex。
   **交回客户端** 会让 Codex 显示原生审批提示。
4. 用量面板的 Codex 5 小时 / 7 天额度读取自本地 rollout 记录
   （`$CODEX_HOME/sessions/**/rollout-*.jsonl`），只读、不联网。

说明：Codex 的提问与 Plan 不在 hooks 协议内，继续在 Codex 原生界面处理。
升级 helper 路径后可在集成卡片点 **更新** 自动迁移托管条目；**卸载** 只移除
WinIsland 的条目。

### Antigravity（状态 + 只读提示）

1. 在集成卡片点 **安装**。WinIsland 会在
   `%USERPROFILE%\.gemini\config\hooks.json` 中写入名为
   `winisland-antigravity` 的顶层定义，不改动其他定义。
2. 重启 Antigravity。会话、工具步骤与完成/出错状态会出现在岛上。

限制：Antigravity hooks 不支持把审批或问答决定回写，因此**审批与回答仍在
Antigravity 原生界面完成**；WinIsland 会把 `ask_question` 显示为只读步骤提示。
如果该文件含注释或尾逗号（HuJSON），WinIsland 会拒绝改写并如实提示，避免丢掉
你的注释。

### DeepSeek Harness（状态 + 审批 + 提问 + 延后提问 + 跳回）

DSH 通过 Cordis 插件接入，安装方式见
[packages/dsh-plugin/README.md](../packages/dsh-plugin/README.md)。简要步骤：

```powershell
cd packages/dsh-plugin
node prepare.mjs --dest "C:/WinIslandData/dsh-plugin"
dsh plugin --profile web add "link:C:/WinIslandData/dsh-plugin"
# 使用 DSH 桌面端时把 web 换成 desktop；随后重启对应 profile
```

插件会读取 `%LOCALAPPDATA%\WinIslandData\connection.json` 连接本机核心，无需手工
填写端口或 token。支持：

- 回合、工具调用、完成/出错/中断状态与标题；
- 岛内审批（允许一次 / 拒绝 / 交回客户端）；
- 岛内提问（单选、多选、自填、多题向导），以及 DSH 的延后提问；
- 点击 **跳转** 时，在已打开的 DSH 页面切到对应会话（需要 DSH 页面保持打开）。

范围授权、计划审阅以及带 `intent` 的特殊问题继续在 DSH 原生端处理。

### VS Code 系列集成终端（跳回对应终端）

VS Code / Cursor / Windsurf / Antigravity IDE 的集成终端里运行 Agent 时，
安装随发布包提供的 `winisland-vscode-0.1.0.vsix`：

```powershell
code --install-extension winisland-vscode-0.1.0.vsix
# Cursor / Windsurf：使用各自的 CLI（cursor / windsurf），或手动复制到
# %USERPROFILE%\.vscode\extensions\winisland.winisland-vscode-0.1.0\
```

重启编辑器。之后在岛上点 **跳转**，WinIsland 会把请求只投递给包含该会话终端
的那个编辑器窗口；扩展按 cwd / 终端名优先匹配终端并切过去。设置项：
`winisland.enabled`、`winisland.connectionFile`（默认
`%LOCALAPPDATA%\WinIslandData\connection.json`）。它只访问本机回环地址，
不会上传任何内容。详见
[packages/vscode-ext/README.md](../packages/vscode-ext/README.md)。

> 实测提示：直接启动的 VS Code 1.150 窗口里，扩展宿主拿到的
> `VSCODE_IPC_HOOK_CLI` 可能为空（OutputChannel 显示 `ipc=empty`）。此时核心把下一个
> 编辑器跳转交给正在轮询的窗口，由它按 cwd / 终端名匹配终端，多窗口下可能先到先得；
> 若扩展宿主能继承该变量则按窗口精确路由。

## 3. 日常使用

### 收起态小岛

- 贴顶居中，显示最需要你注意的摘要：`N 项待处理` → `N 个会话工作中` →
  `N 个会话出错` → `N 个会话有新动态` → `一切安静`。
- 右侧彩色圆点代表最近的会话与状态；有请求时显示琥珀色待处理角标。
- **鼠标移入即展开**；移开后经过「收起延迟」（默认 420 ms）自动收起。
- 首次使用尚无可识别的 Agent 接入时，空会话页会显示引导提示与白色主按钮
  **接入 Agent →**，点击直接切到设置页完成 Codex / Antigravity / DSH 接入；
  已接入但暂无会话时显示「打开设置」入口。

### 视觉与动效（对齐 Vibe Island）

- 界面自 0.4.0 起对齐 [vibeisland.app](https://vibeisland.app/zh/) 的像素终端风格：
  暖炭黑点阵画布、悬浮的近黑胶囊、带红黄绿三色窗点的终端窗格卡片、`$` 开头的
  命令块、`#` 开头的请求标题，以及绿/蓝/橙/青/紫的状态语义色。
- 字体随应用自托管（离线可用）：品牌与分区标签用 **Departure Mono / Geist Pixel
  Square**，正文与代码用 **JetBrains Mono**，中文回退到系统字体；字体许可与
  来源见 [THIRD_PARTY_NOTICES.md](../THIRD_PARTY_NOTICES.md)。
- 动效包括弹簧展开/收起、活跃标签填充、品牌 `WINISLAND_` 光标闪烁、working/等待
  状态点脉冲、卡片逐张入场与 Toast 弹入。**设置 → 体验 → 减弱动效** 可关闭全部动画。

### 展开面板

- 顶部标签：**会话 / 用量 / 设置**；有新请求到达时自动展开。
- 右上角：📌 固定展开（移开鼠标也不收起）、⌃ 收起。
- 新请求会播放提示音（可在设置中关闭/调整）。

### 会话卡片

- 每张卡显示 Agent 标识、会话标题、项目 · 分支 · 模型 · 思考档位、状态与最近
  活动时间；点击标题或 **跳转** 可回到原会话（并清除未读）。
- 工作中显示当前执行的命令/步骤；完成显示可折叠的 Markdown 回复；出错显示
  错误信息。
- 底部可 **归档** 或 **移除** 卡片。
- 列表底部会出现 **已归档（N）** 折叠项；展开后可对任意归档卡片点 **恢复**。

### 静默规则

在 **设置 → 静默规则** 中输入关键词并回车（可添加多个）。标题、首条提示词、
最近工具名或当前步骤包含关键词（不区分大小写）的会话会被隐藏，同时不会播放
提示音、自动展开或发送系统通知。在列表中点击关键词右侧的 × 即可移除规则。

### 全局快捷键

任意窗口下按 **Ctrl + Alt + I** 可切换岛的展开 / 收起状态（全屏应用自动隐藏
期间不响应）。如果快捷键被其他程序占用，WinIsland 会在日志中记录注册失败，
其余功能不受影响。

按 **Ctrl + Alt + O** 会展开岛并打开**会话切换器**：输入关键词筛选（标题、
项目、模型、首条提示词），用 ↑ / ↓ 选择，Enter 跳转到选中会话，Esc 或点击
遮罩关闭。切换器打开期间会临时获得键盘焦点以便输入，关闭后恢复不抢焦点。

### 审批卡

- 显示操作标题、工具、风险提示、命令/参数（长内容可展开全部）与 Agent 给出的
  原因。
- **允许一次**：把批准送回 Agent（Codex：`allow`；DSH：`allowed-once`）。
- **始终允许**：仅在 Agent 明确提供时出现（当前 Codex hooks 与 DSH 插件不提供，
  使用原生界面处理范围授权）。
- **拒绝**：可附理由后确认；Agent 收到拒绝与反馈。
- **交回客户端**：不在岛内决定，让原客户端显示它自己的提示/流程。
- 请求过期、Agent 取消或 helper 断开时会自动移除卡片，不会留下幽灵请求；
  重启 WinIsland 后待处理请求仍可恢复（对端仍有效时）。

### 提问卡

- 单选点击选项；多选可勾选多项；可在「自定义回答」中填写任意文本。
- 多题时用「上一题 / 下一题」切换，全部回答后「提交答案」。
- **交回客户端** 始终可用；DSH 延后提问卡片会带「延后提问」标签。

### 计划审阅卡

- 渲染 Markdown 计划正文；可填写反馈后 **批准计划** 或 **拒绝**；
- 或 **交回客户端** 在原生端审阅。

### 用量页

- 按 Provider / 账号显示各额度窗口的百分比、进度条、重置倒计时与数据新鲜度；
  数据过期会标注「可能已过期」。
- 顶部显示提醒规则：默认 80% 提醒，100% 必报，重置时提醒；每个窗口每个周期
  只提醒一次，重启不会重复提醒。
- **Codex**：5h / 7d 额度由本地 rollout 自动读取（百分比进度条、重置倒计时）。
- **DeepSeek Harness**：自动读取 DSH cost-tracker 插件的本地账本
  （`$DSH_HOME/storages/cost-tracker-records.json`，默认 `~/.dsh/...`，只读），
  显示滚动 **24h / 7d** 的 ¥ 花费、token 总量与调用次数；账本缺失或损坏时静默跳过。
  花费类窗口没有百分比，不触发阈值告警。
- **Antigravity**：自动调用官方 CLI 的只读子命令 `agy.exe usage --json`（需要
  Antigravity CLI **≥ 1.5.22** 并已登录；本机 1.5.30 验证通过），显示 Gemini 5h/7d
  与 Claude/GPT 5h/7d 的已用百分比与重置倒计时。后台每 60 秒查询一次，单次硬超时
  10 秒（官方 CLI 通常需 4–6 秒，超时/缺失/未登录时会跳过本次并在约 8 秒后重试）；
  不读取任何 token/cookie，不打印 CLI 输出。可用环境变量 `ANTIGRAVITY_CLI_PATH`
  指定 CLI，`ANTIGRAVITY_HOME` 覆盖状态根目录。

### 设置页

- **语言**：简体中文 / English 即时切换。
- **面板**：移开后收起延迟、展开面板高度、距屏幕顶部偏移（后两者保存到
  `%LOCALAPPDATA%\WinIslandData\prefs.json` 并立即生效）。
- **显示**：是否显示模型名、输出速度。
- **体验**：提示音、减弱动效、开机自启（写入当前用户 Run 注册表项）。
- **Agent 接入**：见上文第 2 节。
- **关于**：版本、**检查更新**、协议版本、数据目录、本地服务端口与管道名；可一键
  打开数据目录，以及 GitHub 仓库 / 发布页 / 问题反馈链接。**检查更新**只在点击时
  访问 GitHub Releases 最新版页面并跟随重定向得到最新 tag（不消耗 API 配额）：
  已是最新时显示绿字「已是最新 vX」；有新版时显示 **下载更新 vX** 与发布页入口。
  点击下载后从官方 Release 流式下载 `WinIsland_<版本>_x64-setup.exe` 到
  `<数据目录>\updates\`（显示百分比进度，校验大小与 PE `MZ` 头）；完成后出现
  **启动安装程序** 按钮，点击即启动 NSIS 安装向导并自动退出 WinIsland。
  应用不会在后台自动检查或静默安装；安装包目前未签名，Windows SmartScreen 仍可能
  提示「未知发布者」。

### 托盘与快捷操作

- 左键单击托盘图标：展开 / 收起面板。
- 右键菜单：**展开 / 收起面板**、**打开数据目录**、**退出 WinIsland**。
- 退出时会清理 `connection.json`；未完成的待处理请求在下次启动时按状态恢复。

### 通知与全屏

- 新的审批 / 提问 / 计划、任务完成或出错时，会发送 Windows 系统通知（标题与
  会话相关，正文为摘要）；可在 **设置 → 体验 → 系统通知** 中关闭。
- 当前台有全屏应用（游戏、演示、全屏视频等）覆盖整个显示器时，岛会自动隐藏、
  暂停提示音与自动展开；退出全屏后恢复显示。全屏判定不把桌面外壳当作全屏应用。
- **安静时段**（设置 → 安静时段）：可设置起止时间（支持 22:00 → 07:00 跨午夜）。
  时段内不播放提示音、不自动展开、不发送系统通知，但卡片仍会正常出现；开始与
  结束时间相等视为不启用。
- **Glance 完成模式**（设置 → 体验）：开启后任务完成不播放完成音、不发送完成
  通知，岛只在收起态显示「任务已完成」与淡绿色状态点；审批/提问仍会正常提醒。

### 终端回退（Windows Terminal / WezTerm / conhost）

对于没有精确桥的终端会话，点击 **跳转** 时会按以下顺序尽力定位：

1. 若会话在 WezTerm 中（`WEZTERM_PANE`），调用 `wezterm cli activate-pane` 激活对应
   窗格（精确到 pane）。
2. 若会话在 Windows Terminal 中（`WT_SESSION`），或 Codex 深链无法交给 Codex
   桌面端时，按项目名 / 目录名 / 会话标题匹配终端窗口标题并切到前台；无法匹配
   标题时激活一个 Windows Terminal / 控制台窗口。这是**应用级**回退，不会选择
   特定 tab。
3. Antigravity 桌面端继续使用窗口激活；在 VS Code 系列集成终端中的会话优先交给
   上面的编辑器扩展处理。

### 高级：本地 API 与诊断

除插件使用的端点外，本机脚本也可以复用 `connection.json` 里的端口与 token：

- `POST /v1/navigation/request`，body `{"session_id":"..."}`：请求回到该会话并返回
  `NavigationTarget`；未知会话返回 404。
- `GET /v1/diagnostics`：查看编辑器桥计数（长轮询次数、带 IPC 的轮询次数、命中数、
  ack 数、队列长度与最近一次 `ipc`），可用来确认 VS Code 扩展是否真的在轮询/回执。

除 `/v1/health` 外都需要请求头 `x-winisland-token: <connection.json 中的 token>`；服务
只监听 `127.0.0.1`。

## 4. 隐私与数据

- WinIsland 不需要账号，没有默认遥测，不会上传对话内容。
- 与 Agent 的全部通信都在本机：命名管道（当前用户）或 `127.0.0.1` 回环 HTTP
  （每次启动随机端口 + 64 位十六进制随机 token）。
- 唯一可能的外部网络请求是你在 **设置 → 关于 → 检查更新 / 下载更新** 手动触发的
  `github.com/.../releases/latest` 查询与官方安装包下载；不做遥测、不上传会话或
  用量数据。
- 数据保存在 `%LOCALAPPDATA%\WinIslandData\`：`state.db`（会话卡片、已决请求、用量
  快照）、设置、`prefs.json`、`logs/` 与 WebView2 缓存。可随时在设置页打开该
  目录或整体删除（删除前请退出应用）。
- 卸载：先在 **设置 → Agent 接入** 卸载 Codex / Antigravity hooks（以及按
  DSH 插件 README 移除插件），再从 Windows「已安装的应用」卸载 WinIsland；
  如需彻底清除数据，手动删除 `%LOCALAPPDATA%\WinIslandData\`。

## 5. 故障排查

| 现象 | 排查 |
|---|---|
| 启动后没有岛 | 查看 `%LOCALAPPDATA%\WinIslandData\logs\winisland.log.*`；确认 WebView2 Runtime 已安装；检查是否被其他置顶窗口（如另一个同类工具）遮挡 |
| Codex 里没有审批卡 | 确认集成页显示「已是最新」；在 Codex `/hooks` 里已信任条目；**重启 Codex**；确认 `winisland-hook.exe` 与主程序在同一目录 |
| 集成页提示 `缺少 winisland-hook.exe` | 便携包需完整解压（两个 exe 同目录）；从源码运行时先 `cargo build -p winisland-hook` |
| 集成页提示配置含注释/尾逗号 | WinIsland 不会改写这类文件；请先移除注释/尾逗号，或手动在 hooks 配置中添加 `winisland-hook.exe --source codex` 条目 |
| Antigravity 审批/回答不能点 | 这是 Antigravity hooks 的能力限制：审批与回答保留在原生端；WinIsland 显示状态与只读步骤 |
| DSH 卡片不出现 / 审批没有反应 | 确认 DSH 插件已安装并重启 profile；确认 WinIsland 正在运行且 `connection.json` 存在；查看 DSH 日志及 `packages/dsh-plugin/README.md` 的排查章节 |
| DSH 点击跳转没有切换会话 | 需要打开对应的 DSH Web/桌面页面；页面关闭时只记录请求 |
| 岛抢走了输入焦点 | 只有焦点位于岛内文本框时才会临时接管键盘；离开输入框自动恢复不抢焦点。若异常请提交 issue 并附日志 |
| 用量一直为空 | Codex 需本机有近 8 天内的本地 rollout 记录；DSH 需 cost-tracker 账本存在（`~/.dsh/storages/cost-tracker-records.json`）；Antigravity 需安装 ≥ 1.5.22 的 `agy.exe` 并已登录（每次查询约 4–6 秒，单次 10 秒超时；可设 `ANTIGRAVITY_CLI_PATH`）。三者缺失或失败时静默跳过 |
| 安装包被 SmartScreen 拦截 | 当前预览版未签名；可选择「更多信息 → 仍要运行」或使用便携包 |

提交问题时请附上版本、Windows 版本、相关 Agent 版本、复现步骤与脱敏后的日志。
