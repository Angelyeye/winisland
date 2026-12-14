# WinIsland 跳回终端扩展（VS Code 系列）

WinIsland 的「跳回终端」编辑器扩展：在 WinIsland 里点击某个会话的「跳回终端」后，扩展会让**正确的 VS Code 窗口**把对应终端切到前台并聚焦，然后向 WinIsland 核心确认（ack）这次跳转。

- 适用：Visual Studio Code 以及兼容 VS Code 扩展 API 的 Cursor、Windsurf、Antigravity IDE（`engines.vscode: ^1.85.0`）。
- 零第三方运行时依赖：只用 Node 内置模块（`node:fs`、`node:path`、`node:os`、全局 `fetch`、`AbortController`）与 VS Code API。
- 本地回环通信：只访问 `127.0.0.1` 上的 WinIsland 核心，不联网、不执行命令、不读写工作区文件。

## 功能

1. 扩展在 `onStartupFinished` 时激活，在 OutputChannel **WinIsland** 中记录日志。
2. 读取 WinIsland 的 `connection.json`，校验 `v === 1`、`port` 为 `1..65535` 的整数、`token` 为 64 位小写十六进制。
3. 携带 `x-winisland-token` 头发起长轮询：

   ```http
   GET http://127.0.0.1:<port>/v1/editor/navigation?wait_ms=20000&ipc=<encodeURIComponent(VSCODE_IPC_HOOK_CLI)>
   ```

   - 总是带 `ipc` 参数（环境变量为空时传空字符串 `ipc=`），让核心把任务路由到会话所在的 VS Code 窗口。
   - 单次请求超时为 `wait_ms + 5000ms`（默认 25 秒），覆盖响应体的读取。
4. 收到 `204`：本次长轮询没有任务，立即开始下一次长轮询（不退避）。
5. 收到 `200` + target `{ id, session_id, agent, created_at, cwd?, ipc_hook? }`：
   - 在 `vscode.window.terminals` 中按下方优先级挑选终端；
   - 调用 `terminal.show(false)`（`preserveFocus: false`，把焦点交给终端）；
   - 调用 `POST /v1/navigation/ack`，请求体为 `{"id":"<target.id>"}`，带同样的 token 头。
6. 收到 `401/403/404/400/5xx`、连接被拒、超时、连接文件缺失/损坏/校验失败、target 解析失败：写日志后按 **1.5s → 3s → 5s → 5s …** 退避重试（上限 5 秒），成功后重置退避；任何错误都不会抛出未捕获异常。
7. 每个轮询周期都会重新读取 `connection.json`（不缓存 token/端口），核心重启换了端口或 token 后会自动恢复；读文件本身失败也会退避重试。
8. 设置变更即时生效：
   - `winisland.enabled` 改为 `false`：立刻中止在途长轮询、停止轮询并释放定时器；改回 `true` 重新开始。
   - `winisland.connectionFile` 改变：中止旧连接上的轮询，立即用新文件开始。
   - 其它无关设置变更不会重启轮询。
9. `deactivate()` / 停用扩展：abort 在途请求、清理退避定时器、注销所有监听器。

## 安装

仓库不提交生成的 `.vsix`（`dist/` 已在 `.gitignore` 中忽略），请先在 `packages/vscode-ext` 目录构建（需要 Node 18+）：

```powershell
# 在 packages/vscode-ext 目录
node scripts/build-vsix.mjs
# 输出：dist/winisland-vscode-0.1.0.vsix
```

脚本不依赖 `vsce` 或任何 npm 包：用 Node 内置 `zlib` 手写 ZIP/VSIX，内容为 `[Content_Types].xml`、`extension.vsixmanifest`、`extension/package.json`、`extension/extension.js`、`extension/README.md`。

### 方式 A：用 IDE 命令行安装 `.vsix`

```powershell
code --install-extension dist\winisland-vscode-0.1.0.vsix
```

Cursor / Windsurf / Antigravity IDE 使用各自的 CLI（与 VS Code 的 `--install-extension` 参数兼容）：

```powershell
cursor --install-extension dist\winisland-vscode-0.1.0.vsix
windsurf --install-extension dist\winisland-vscode-0.1.0.vsix
antigravity --install-extension dist\winisland-vscode-0.1.0.vsix
```

如果 CLI 不在 `PATH` 中，请使用对应 IDE 安装目录里的完整可执行文件名，或在 IDE 的扩展视图右上角 `...` → **Install from VSIX...** 选择该文件。安装后重新加载窗口（命令面板：`Developer: Reload Window`）。

> 本次交付已在 Windows 上用 VS Code 1.150.0 的 `code` CLI 做了真实安装验证：使用隔离的 `--extensions-dir` 与 `--user-data-dir` 安装该 VSIX 成功，`--list-extensions --show-versions` 输出 `winisland.winisland-vscode@0.1.0`（未改动默认扩展目录）。Cursor / Windsurf / Antigravity IDE 的 CLI 名称与安装行为未实机验证；若某个 IDE 不接受该 VSIX，请改用方式 B。

### 方式 B：手动复制扩展目录

`.vsix` 是一个 ZIP：解压后，把其中 **`extension/` 目录里的内容**（`package.json`、`extension.js`、`README.md`）复制到以 `发布者.名称-版本` 命名的扩展目录：

```text
%USERPROFILE%\.vscode\extensions\winisland.winisland-vscode-0.1.0\
├── package.json
├── extension.js
└── README.md
```

Cursor 把 `.vscode` 换成 `.cursor`，Windsurf 换成 `.windsurf`；Antigravity IDE 请使用其自身的扩展目录（以该 IDE 实际约定为准）。复制完成后重启 IDE。请不要把 `extension.vsixmanifest` 等打包元数据放进该目录。

### 方式 C：开发模式直接加载源码目录

```powershell
code --extensionDevelopmentPath="C:\path\to\repo\packages\vscode-ext"
```

这会以未打包的源码目录（`package.json` + `extension.js`）启动一个扩展开发宿主窗口。

## 设置

| 设置项 | 类型 | 默认值 | 说明 |
| --- | --- | --- | --- |
| `winisland.enabled` | `boolean` | `true` | 是否启用 WinIsland 跳转轮询。关闭会立即中止在途请求；重新打开后恢复。 |
| `winisland.connectionFile` | `string` | `""`（空） | `connection.json` 的路径。留空使用 `%LOCALAPPDATA%\WinIslandData\connection.json`。建议填绝对路径；改动后轮询立即切到新文件。 |

在 VS Code 设置界面搜索 `winisland`，或编辑 `settings.json`：

```json
{
  "winisland.enabled": true,
  "winisland.connectionFile": ""
}
```

两个设置项都通过 `contributes.configuration` 声明。`winisland.enabled` 为窗口级设置（可在单个窗口关闭），`winisland.connectionFile` 为应用级设置。

## 终端匹配策略（明确约定）

候选只来自当前窗口的 `vscode.window.terminals`，按以下优先级从上到下匹配：

1. **cwd 匹配**：`terminal.creationOptions.cwd`（字符串或 `Uri.fsPath`）与 `target.cwd` 归一化后相等。
   - 归一化是词法级的：`/` 与 `\` 等价、连续分隔符折叠、忽略末尾分隔符（盘符根保留）、Windows 大小写不敏感；不访问文件系统，不解析短文件名/符号链接/环境变量。
2. **名称匹配**：`terminal.name` 等于 `target.cwd` 的 basename（不区分大小写），优先于「包含 basename」；两者都先于后续兜底。
3. **只有一个终端**：直接使用它（无论 cwd/名称是否匹配）。
4. **兜底**：最近激活过的终端（监听 `onDidChangeActiveTerminal`，初始值取 `window.activeTerminal`）→ 当前 `activeTerminal` → 列表中的最后一个终端。
5. **没有任何终端**：不崩溃，写日志，**仍然 ack**（见下）。

同一优先级内若有多个候选：最近激活且属于候选的终端 → 当前活动且属于候选的终端 → 列表中第一个候选。

> 不使用终端 shell integration API（`terminal.shellIntegration`），因此不要求用户开启 shell integration；代价是无法读取终端真实运行中的 cwd/进程，只能基于创建时的 cwd 与名称做最佳努力匹配。

### 没有终端 / `show()` 失败 / ack 失败时的策略

WinIsland 核心在 `GET` 返回 target 时就把该 target 弹出，不会再重发一次。因此：

- **没有终端**：写日志 `no terminal available ...; acknowledging target without switching`，不调用 `show`，但**仍然 POST ack**，避免核心侧目标卡在「已弹出但未确认」状态。
- **`terminal.show(false)` 抛错**：记录错误，仍然 ack，避免目标卡住。
- **ack 请求失败/非 2xx**：记录日志，不重放 `show`，继续下一次轮询（不会因 ack 失败崩溃或卡死循环；若核心重启/鉴权变化，后续轮询会按错误退避）。
- **`enabled=false` 或 dispose 导致正在进行的 ack 被 abort**：直接退出，不重试，不记录为未捕获异常。

## 多窗口与 `VSCODE_IPC_HOOK_CLI`

- 扩展在每次长轮询时把 `process.env.VSCODE_IPC_HOOK_CLI` 作为 `ipc` 查询参数发送（为空也显式发送 `ipc=`）。本机 VS Code 1.150 实测：直接启动的窗口里扩展宿主的该变量为空（OutputChannel 显示 `ipc=empty`），而 VS Code 集成终端中的 shell 通常能拿到该变量。
- 核心按 `ipc` 把 target 路由到对应窗口；扩展不会把只属于其他窗口的 target 当作自己的任务去抢（实际上由核心过滤），也不会在请求里省略 `ipc`。
- `target.ipc_hook` 只作为核心返回的信息，不用于本地二次过滤：核心返回给本窗口的 target 一律按 cwd/名称在本窗口匹配。
- 若扩展宿主的 `VSCODE_IPC_HOOK_CLI` 为空，核心按「未指定 ipc」处理并把下一个编辑器目标交给正在轮询的窗口，此时多窗口行为退化为「哪个窗口先收到就在哪个窗口尝试跳转」，由该窗口按 cwd/终端名匹配终端。多窗口重度用户建议保持单一工作区窗口，或确认自己的启动方式能让扩展宿主继承 `VSCODE_IPC_HOOK_CLI`。
- `extensionKind` 声明为 `ui`，避免在远程/容器工作区中把扩展装到远端而拿不到本地终端与本机 IPC 环境变量。
- 远程/SSH/Dev Container 中打开的终端不一定出现在本地窗口的 `terminals` 里，匹配仍是最佳努力。

## 隐私与安全

- 只读取本机 `connection.json`（路径来自设置或 `%LOCALAPPDATA%`）；不读取工作区文件，不写文件。
- 只向 `http://127.0.0.1:<port>` 发起请求，不访问任何外部主机，无遥测、无更新检查、无远程日志。
- token 只从 `connection.json` 读取，只放在 `x-winisland-token` 请求头里；不写入日志、不拼进 URL、不出现在错误信息中。日志对任何 64 位十六进制串及已见 token 做脱敏处理，HTTP 错误只记录状态码，不记录响应体或请求头。
- 不执行 shell 命令、不创建/关闭终端、不向终端发送输入；只调用 `terminal.show(false)`。
- 不要求也不使用 shell integration；workspace trust 限制下也可用（已声明 `untrustedWorkspaces.supported: true`），因为不执行工作区代码。
- OutputChannel「WinIsland」只在本机 IDE 内显示运行日志（目标 id、匹配依据、错误原因、重试间隔）。

## 限制与已知未验证项

- **匹配是尽力而为**：cwd 只能取自 `terminal.creationOptions.cwd`（用户手动 `cd` 过、或由其他扩展/任务创建而未带 cwd 的终端只能靠名称）；名称包含匹配（如 basename `app` 会命中名为 `my app`、`app-server` 的终端）可能选错，多个同名终端按最近激活兜底。
- **仅 VS Code 系列**：使用 VS Code 扩展 API；不适用于 Visual Studio、JetBrains 系列或独立终端。
- **依赖 WinIsland 核心提供 `/v1/editor/navigation`**：核心版本过旧（404）、核心未启动、`connection.json` 不存在/过期/被写坏都会退避重试并写日志；扩展不会自动启动核心。
- **不使用 shell integration API**，因此不会获取终端实时 cwd/PID/command，也不会自动 split 新终端；没有匹配时会展示兜底终端而不是询问用户。
- **多窗口正确性依赖核心按 `ipc` 路由**以及扩展宿主环境中存在标准 `VSCODE_IPC_HOOK_CLI`；见上一节。实测该变量在直接启动的 VS Code 1.150 扩展宿主中为空，此时退化为先到窗口按 cwd/名称匹配。
- **实机验证结果**：自动化测试在 Node 24.22.3 下使用本地 mock HTTP 核心与假 `vscode` API 完成；VS Code 1.150.0 的真实 `code --install-extension`（隔离扩展目录）已通过。2026-12-15 在真实 VS Code 1.150.0 窗口（隔离 `--user-data-dir`/`--extensions-dir`）中加载扩展宿主，并用真实 WinIsland 核心完成两轮端到端验证：① 窗口未开终端时，`exthost.log` 记录 `ExtensionService#_doActivateExtension winisland.winisland-vscode`（`onStartupFinished`），OutputChannel 显示扩展已激活并连接（`ipc=empty`），核心 `/v1/diagnostics` 显示长轮询与入队后 2 秒内 `editor_matches=1`、`navigation_acks=1`，日志记录 `no terminal available ... acknowledging target without switching`；② 通过 `Ctrl+Shift+\`` 在真实窗口打开集成终端后再次入队同一会话，OutputChannel 记录 `target ... -> terminal "cmd" (matched by only-terminal); revealing terminal`，随后 `acknowledged`，实机截屏确认底部终端面板已显示、顶部 WinIsland 胶囊显示「1 个会话工作中」。**尚未验证**：多个同名/不同 cwd 终端时的匹配优先级、扩展宿主继承非空 `VSCODE_IPC_HOOK_CLI` 时的多窗口精确路由、Cursor / Windsurf / Antigravity IDE 兼容性，以及非 Windows 系统。
- 扩展**没有**提供命令面板命令或状态栏 UI；是否生效通过 OutputChannel「WinIsland」的日志判断。

## 开发与测试

在 `packages/vscode-ext` 目录：

```powershell
node --test                 # node:test，单元测试 + 本地 mock HTTP 集成测试 + 打包测试
node scripts/build-vsix.mjs # 生成 dist/winisland-vscode-0.1.0.vsix
```

测试不依赖真实 `vscode` 模块：`extension.js` 顶层不 `require('vscode')`，只在 `activate()` 里惰性加载；控制器工厂 `createController({ vscode, fetchImpl, env, sleep, ... })` 可完全注入。测试覆盖：

- `validateConnection` / `readConnection`：`v:1`、端口范围、token 正则、坏 JSON、缺失文件、失败消息不含 token。
- `normalizeCwd` / `pickTerminal`：cwd 归一化、名称精确/包含、唯一终端、最近激活兜底、多候选 tie-break、无终端。
- `computeBackoffDelay`：默认 1.5s → 3s → 5s 上限。
- 本地 `node:http` 模拟核心：校验 `x-winisland-token`、`wait_ms`、`ipc` 查询参数；200 → `show(false)` → ack 的顺序与 ack 请求体；204 连续轮询；401/403/404、坏 target、超时、连接被拒/缺文件时的退避与恢复；无终端仍 ack；`show` 抛错仍 ack；ack 失败不崩溃；`enabled` 开关、`connectionFile` 切换、deactivate/dispose 中止请求；两个窗口按 IPC 各取自己的 target；日志不含 token。
- 打包测试：解压校验生成的 ZIP 条目、CRC、manifest/Content_Types、`package.json` 内容与源文件一致。

### 文件结构

```text
packages/vscode-ext/
├── package.json          # 扩展清单、设置、激活事件
├── extension.js          # 扩展入口 + 可注入的控制器/纯函数（CommonJS）
├── README.md
├── .gitignore            # 忽略 dist/、*.vsix
├── scripts/build-vsix.mjs # 无依赖 ZIP/VSIX 打包器
├── dist/winisland-vscode-0.1.0.vsix  # 构建产物（不入库）
└── test/                 # node:test 测试、假 vscode、mock 核心、ZIP 读取器
```

## 故障排查

打开命令面板 → `Output: Focus on Output View`（或底部面板 Output 标签）→ 选择 **WinIsland** 通道：

| 日志 | 含义与处理 |
| --- | --- |
| `connection unavailable: ... (ENOENT)` | 核心未启动或 `connectionFile` 路径不对；启动 WinIsland 核心，或修正设置。 |
| `connection file rejected: ...` | `connection.json` 版本/端口/token 不符合契约（可能核心正在写入或版本不匹配）；稍后会自动重试。 |
| `poll returned HTTP 401`（或 403） | token 不匹配：核心重启后 `connection.json` 已更新，扩展会在下次读文件时自动换新 token；若持续出现检查是否配置了旧文件。 |
| `poll returned HTTP 404` | 核心未提供 `/v1/editor/navigation`（版本过旧）或地址不是当前核心；升级/重启核心。 |
| `poll request failed: ... ECONNREFUSED` | 核心未监听或已退出；等待核心重启并重读 `connection.json`。 |
| `no terminal available ...; acknowledging target without switching` | 本窗口没有终端（或扩展装在了错误的窗口/远程侧）；先在 VS Code 中打开一个终端。 |
| `missing ...`/`poller stopped (disabled)` | `winisland.enabled` 被关闭。 |

## License

MIT
