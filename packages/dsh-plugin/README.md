# WinIsland × DeepSeek Harness（DSH）插件

`@winisland/dsh-plugin` 把 DeepSeek Harness 的会话活动送到 [WinIsland](../../README.md) 的 Windows 桌面上，并把你在 WinIsland 上的审批/回答决定写回正在运行的 DSH 会话。它是 DSH 的 Cordis Host 插件 + Web 客户端脚本，所有通信只走 `127.0.0.1` 回环地址。

- 包名：`@winisland/dsh-plugin`（`package.json` 的 `name`、`cordis.patch.yml` 的 `name`、`client.js` 的 `id` 三处一致）
- 插件行 id：`winisland-dsh-plugin`
- 无第三方 npm 依赖；ESM；目标 Node.js ≥ 20（本机以 Node v24.22.3 验证）
- 参考的已安装 DSH 版本：`@deepseek-ai/dsh 0.3.0-rc.2`（Desktop 打包源码 `F:\DeepSeek Harness\resources\app.asar\dsh\`）

## 目录内容

| 文件 | 说明 |
| --- | --- |
| [package.json](./package.json) | 包清单、`dsh.bundle.patch`、`dsh.client`、`scripts.test` |
| [cordis.patch.yml](./cordis.patch.yml) | 插入插件行 `winisland-dsh-plugin`（`name: '@winisland/dsh-plugin'`） |
| [index.mjs](./index.mjs) | Host 插件入口：`apply(ctx)` / `attach(ctx, config, deps?)`、事件归一化、审批/提问拦截、延后提问轮询 |
| [transport.mjs](./transport.mjs) | WinIsland 本机 HTTP 客户端：连接文件严格校验与 mtime 缓存、events/decision/cancel/navigation/ack |
| [relay.mjs](./relay.mjs) | Host 侧导航 relay：随机 route、Host/Origin 校验、只向页面暴露 `{session, request_id}` |
| [client.js](./client.js) | DSH Web 客户端脚本：`window.__ModuleLoader__` 注册、`uiWorkspace.openSession` + `window.focus` + ack |
| [prepare.mjs](./prepare.mjs) | CLI：校验连接文件、分配临时端口/随机 route、生成可安装目录并打印安装指令 |
| [test/](./test) | `node --test` 测试：mapper、transport、host、questions、relay、prepare（本地 mock HTTP + 假 ctx，不依赖真实 DSH/WinIsland 进程） |
| [testlib/helpers.mjs](./testlib/helpers.mjs) | 测试辅助（不计入测试用例）：mock WinIsland HTTP 服务、假 Cordis ctx、临时连接文件与 `setupHost` |

`prepare.mjs` 会把 `index.mjs`、`transport.mjs`、`relay.mjs`、`client.js`、`package.json`、`cordis.patch.yml` 拷到目标目录，并额外生成 `config.json`。**请始终安装生成的目录**，不要直接把源码目录 `link:` 进 DSH（源码目录没有 `config.json`；直接加载时 `apply` 会打印一次警告并安全停用）。

## 安装

### 方式一：由 WinIsland 设置页安装（若当前版本提供该入口）

若 WinIsland 设置页提供 DeepSeek Harness / DSH 插件安装入口，按页面提示执行即可：它会调用本目录的 `prepare.mjs` 生成接入包并给出/执行 `dsh plugin add` 指令。是否提供此入口由 WinIsland 应用版本决定；手动流程与它等价：

### 方式二：手动生成并安装

1. 启动 WinIsland（默认会在 `%LOCALAPPDATA%\WinIslandData\connection.json` 写入 `{v:1,pid,port,token,pipe,started_at,version}`），同时确认 DSH 正在使用哪个 profile：Web 版通常是 `web`，桌面客户端通常是 `desktop`。
2. 在仓库或任意目录用 Node.js 20+ 生成接入包（目标目录应不存在或为空）：

   ```powershell
   # 在 packages/dsh-plugin 目录下；--dest 可以换成任意本机路径
   node .\prepare.mjs --dest "$env:LOCALAPPDATA\WinIslandData\dsh-plugin"

   # 连接文件不在默认位置时：
   node .\prepare.mjs --dest "$env:LOCALAPPDATA\WinIslandData\dsh-plugin" --connection-file "D:\path\to\connection.json"

   # 目标目录非空时重新生成（只覆盖本工具生成的 7 个文件，不删除目录里的其他文件）：
   node .\prepare.mjs --dest "$env:LOCALAPPDATA\WinIslandData\dsh-plugin" --force
   ```

   `prepare.mjs` 会校验连接文件（`v === 1`、`port` 在 `1..65535`、`token` 为 64 位小写 hex），**不会**把 token 写入生成目录；它会打印下一步的安装命令。
3. 把生成的目录作为本地 link 安装到实际 profile，然后重启该 profile（桌面客户端需完全退出后重开）：

   ```powershell
   dsh plugin --profile web add "link:$env:LOCALAPPDATA\WinIslandData\dsh-plugin"
   # 桌面客户端通常为 desktop：
   dsh plugin --profile desktop add "link:$env:LOCALAPPDATA\WinIslandData\dsh-plugin"
   ```

   然后重启 profile（桌面客户端完全退出后重开）。保持 DSH 页面打开，WinIsland 上的「回到会话」才能通过 relay 切回原会话；浏览器/桌面窗口是否被系统置于前台由系统窗口策略决定。
4. 如果之后 WinIsland 重启并更换了端口/token，插件每次调用都会按 mtime 重新读取 `connection.json`，无需重装；如果重新执行了 `prepare.mjs` 换了 relay 端口/route，则需要重启 profile 使新的 `client.js`/`config.json` 生效。

`--connection-file` 缺省为 `%LOCALAPPDATA%\WinIslandData\connection.json`（`LOCALAPPDATA` 缺失时退回 `%USERPROFILE%\AppData\Local\WinIslandData\connection.json`）。`--dest`/`--connection-file` 也可以用 `--dest=...` 形式；相对路径相对当前目录解析。

## 能力

### 会话事件与状态

`index.mjs` 监听 `ctx.on('session/event', ..., { global: true })`，把 DSH 0.3.0-rc.2 的会话事件归一化为 WinIsland `Event`（`v:1, type:"event", source:"dsh"`）并串行 `POST /v1/events`：

| DSH `session/event` | WinIsland `kind` | 说明 |
| --- | --- | --- |
| 某会话的首个实时活动 | `session_start` | 带 `cwd`、已知标题、已知 `meta.model/effort`；每个会话每个插件生命周期只发一次 |
| `session/title`（回合进行中标题变化） | `session_start` | 用更新后的 `title` 同步会话标题；同名不重发。回合结束后的迟到标题不立即发（避免把 WinIsland 的 Done/Error 状态重置为 Idle），留到下一次 `prompt` 携带 |
| `user/message`，且 `data.source.kind === 'user'` | `prompt` | `text` 为可见文本块；带 `turn_id`、已知标题与 meta。系统注入（goal 继续、迟到回答等非 `user` 来源）忽略 |
| `tool/call` | `tool_start` | `tool: { name, summary, input? }`；`input` 为原始 `arguments` 字符串，仅在不超过 12000 字节时发送；`summary` 从 `command/cmd/script/file_path/path/pattern/query/url` 等参数提取一行摘要，否则压平原文 |
| `tool/result` | `tool_end` | 按 `message.toolCallId`/`message.source.callId` 清理并带上工具名 |
| `assistant/message` | 不单独发送 | 累计本轮可见助手文本；最终 `turn_end.turn.text` 使用本轮最后一条非空助手消息 |
| `turn/end` | `turn_end` | 见下方 outcome 映射；带 `turn_id`、`duration_ms`（从 `turn/start` 起算）、`text`、`error` |
| `request/header` | 不单独发送 | 记录 `data.header.config.model` 与 `reasoningEffort` 作为后续事件的 `meta.model/effort` |
| `approval/request`（waterfall 拦截） | `approval_request` | 见「审批」 |
| `user-questions/request`（waterfall 拦截） | `question` | 见「提问」 |
| `userQuestions.continued(agent)` 轮询 | `question`（`deferred:true`） | 见「延后提问」 |

`turn/end` 的 `data.reason.kind` 映射（与 DSH 状态栏一致：只有 `error` 视为错误）：

- `completed`、`max-tokens` → `outcome:"completed"`
- `aborted`、`interrupted`、`forked`、`blocked` → `outcome:"interrupted"`
- `error` → `outcome:"error"`，`error` 取 `reason.error.message`（或字符串形式的 `reason.error`）
- 未知/未来新增的 reason → `completed`（向前兼容）

`origin === 'subagent'` 的子代理会话一律忽略（不产生事件、不拦截审批/提问、不轮询其延后问题）。普通 `side`/`rewind` 会话按普通会话处理。

### 审批（`approval/request`，`{ prepend: true }`）

- 生成 `request_id: "dsh-approval-<uuid>"`；`approval.options` 只提供 `["allow_once", "deny"]`，`allow_always:false`；`risk` 省略。
- 从本轮 `tool/call` 的 `callId` 记录里取原始 `arguments` 字符串：`tool.input` 与 `approval.command` 都是原始字符串（超过 12000 字节则都不发送）；`title` 形如 `"<工具名> · <命令/摘要截断>"`；`reason` 取 `req.reason`。
- 拿不到 `tool/call` 记录、`callId` 缺失或记录的工具名与 `req.toolName` 不一致时，**仍然拦截并展示**工具名与 `reason`（不伪造 command/input）。
- 用带 `AbortSignal` 的长轮询（每次 `GET /v1/requests/{id}/decision?wait_ms=15000`，204 继续，直到拿到决定/请求失效/被取消/网络错误）等待 WinIsland 决策：
  - `allow_once` → 返回 `'allowed-once'`
  - `deny` → 返回 `'rejected'`
  - `return_to_client` → `next()`（交回 DSH 原生审批）
  - `allow_always`、`answer` 或未知决定 → `next()`（范围授权继续走 DSH 原生，本插件不提供）
- `req.signal` 中止 → 返回 `'cancelled'`，并 `POST /v1/requests/{id}/cancel` 清理 WinIsland 上的待处理请求。
- WinIsland 不可达、连接文件无效、事件非 202 被拒、轮询网络错误/HTTP 错误/404/410、决定非法、插件卸载（shutdown）→ 快速回退 `next()`，并尽力 cancel 已发出的待处理请求；不会无限等待，也不会把异常抛给 DSH。

### 提问（`user-questions/request`，`{ prepend: true }`）

- 只拦截「普通问题」：每题有非空字符串 `id` 与 `question`，`options`（若有）是 `{label, description?}` 数组，`multiSelect`（若有）是布尔值，`id` 不重复；**带 `intent`（`plan-review`、`approval` 范围授权等）的问题直接 `next()`** 交回原生。结构异常同样 `next()`。
- 生成 `request_id: "dsh-question-<uuid>"`，`question: { questions:[{id, header?, question, options:[{label, description?}], multi_select, allow_custom:true}], deferred:false }`。DSH 的 `detail` 会以空行并入 `question` 题干（WinIsland 的 QuestionItem 没有 detail 字段）；`header` 保留。
- 答案写回 DSH 的形状为 `{ answers: [{ id, selected: string[], custom?: string }] }`。转换规则：
  - WinIsland `Decision.answers` 的 `answer` 可为 `string`（单选 Text/自填）或 `string[]`（多选 List）；
  - 值等于该题某个选项 `label` → 进 `selected`；其余值 → 进 `custom`；
  - 单选/单值：`custom` 取第一个非 label 值；多选：多个非 label 值按出现顺序以换行 `\n` 合并；空白值忽略；
  - 必须为原请求的每道题各提供至少一个非空答案，否则不回写（回退原生并 cancel）。
- `answer` → 返回 `{ answers }`；`return_to_client` → `next()`；`req.signal` 中止或插件卸载 → `next()` 并 cancel 待处理请求（DSH 的 `ask()` 会按中止的 signal 收尾为 `ASK_ABORTED`）；连接/轮询失败或非法决定 → `next()` 并清理。

### 延后提问（`userQuestions.continued`）

- 只要 `ctx.get('userQuestions').continued` 与 `ctx.get('agents').list` 可用，插件就按周期（默认 1500ms）遍历根 agent 的 continued 问题：
  - 普通且未处理过的问题 → 发 `question`（`deferred:true`，同一套 userId 前缀 `dsh-question-<uuid>`）→ 长轮询等待 WinIsland 决定；
  - 选 `answer` → 写回前再次核对 `continued(agent)` 中同一 `callId` 的问题快照仍完全一致 → 调用 `userQuestions.answer(agent, callId, { answers })`（DSH 会校验每题恰好一条并作为迟到回复 steer 给 agent）；
  - 选 `return_to_client` → 不写回，记为已处理（同一问题不重复弹卡）；问题从 continued 列表消失后再出现会重新提供；
  - 轮询期间每 450ms 检查一次原生状态：问题被原生客户端回答/消失或题干选项变化 → 中止等待、cancel 岛上的旧待处理卡；新快照会在下一周期重新提供，不会拿旧答案写回新问题；
  - `service.answer` 抛错（如原生抢先回答导致 `REPLY_QUEUED`）只记录限频警告，不向上抛出；同一周期只处理一个延后问题。
- 若不支持 `continued`/`answer` 或 `agents.list`（老版本 DSH 或精简组合），延后提问静默不可用，其他功能不受影响。

### 会话跳转（导航 relay + `client.js`）

- `prepare.mjs` 为每次安装分配一个系统临时 `127.0.0.1` 端口与 24 随机字节（48 位小写 hex）route；写入生成目录 `config.json`：`{ connectionFile, relay: { port, route } }`，并把 `client.js` 里的 endpoint 占位符替换成 `http://127.0.0.1:<port>/<route>`。
- Host 侧 `relay.mjs` 只在页面 GET `/<route>` 时才代表页面用 Host 的 token 长轮询 WinIsland `GET /v1/navigation?wait_ms=15000`（204 则 relay 回 204）；**WinIsland 的 token 永远不进入页面**。页面拿到并确认缓存的目标只包含 `{ session, request_id }`（即 WinIsland 目标的 `{ session_id, id }`），不含 agent/created_at/token 等。
- 页面端 `client.js` 通过 `window.__ModuleLoader__.load({ id:'@winisland/dsh-plugin', factory() {...} })` 注册，`inject: ['uiWorkspace','sessions']`。每 450ms `fetch(endpoint)`：200 且 `ctx.sessions.list.getSnapshot().byId` 中存在该会话时，调用 `ctx.uiWorkspace.openSession(session)`、`window.focus()`，然后 `POST` `{ request_id, opened: true }` 确认；会话不在列表或返回 204 时不打开也不 ack。
- relay 收到确认后以 `{ id }` 调用 WinIsland `POST /v1/navigation/ack`；同一目标只接受一次确认（重复/错误 request_id/`opened:false` → 409），确认后返回 204。未确认的目标在 relay 内保留约 4.5 秒供页面重试，之后丢弃并继续领取下一个目标。
- relay 的 HTTP 响应带 `Cache-Control: no-store`；对页面回环 Origin（`http(s)://localhost`、`http(s)://127.0.0.1`，可带端口，或 `null`）返回 CORS 允许头并支持 OPTIONS 预检；错误的 Host/route/Origin 一律 404，错误方法 405，过大/非法 ack 413/400。
- relay 只绑定 `127.0.0.1`。若监听端口被占用或配置无效，只记录一次警告并放弃导航功能，Host 的事件/审批/提问仍正常工作。

## 隐私与安全

- 凭据只从本机 `connection.json` 读取，只通过 `x-winisland-token` 头发往 `127.0.0.1:<port>`；不写入 `config.json`、不进入页面、不进 relay 响应、不打印到日志或错误信息。测试专门断言了这一点。
- 连接文件严格校验 `v === 1`、`port` 为 `1..65535` 整数、`token` 为 `/^[0-9a-f]{64}$/`；任何失败视为无连接并快速回退原生。每次调用按 mtime/ctime/size 缓存按需重读，文件变化自动生效。
- `config.json` 只包含 `connectionFile` 与 relay 的 `port`/`route`。页面端只看得到随机 route 与 `{session, request_id}`。
- 插件自身不写日志文件、不把会话正文/答案落盘；日志只有限频的错误类别（不含 token、正文或答案）。WinIsland 核心收到的事件内容如何存储/展示由 WinIsland 自身隐私策略决定。
- 插件不执行任意命令、不改 DSH 配置；只在 `ctx` 上注册事件监听、effect 与契约内的 HTTP 请求。网络失败/异常全部在插件内部消化（`next()` 或 `'cancelled'`）。

## 限制与已知边界

- **审批只支持单次允许（allow_once）/拒绝（deny）**；范围授权（`allow_always`）、计划审阅（plan-review）、带 `intent` 的范围审批/提问、以及任何非普通结构的问题始终留在 DSH 原生处理，不在 WinIsland 上呈现。
- **会话跳转需要 DSH 页面保持打开**且正在轮询 relay；没有页面时 WinIsland 队列中的 DSH 导航目标会保留，直到页面开始轮询才被领取。窗口是否真正到前台由操作系统/浏览器焦点策略决定，`window.focus()` 可能被忽略。
- **没有 `session_end` 事件**：已安装 DSH 的 `session/event` 没有「会话被释放/关闭」的实时事件；插件在回合结束发 `turn_end`，剩余的 WinIsland 会话由 WinIsland 自己的空闲清理策略处理。插件卸载时不会为每个会话补发 `session_end`。
- **标题**：已安装 DSH 的 `SessionHeader` 没有 `title` 字段；插件用 `session/title` 事件维护标题（并保留旧版 `header.title`/`session.title` 的防御性回退）。标题在回合结束后才到达时不会立刻同步到 WinIsland（避免把完成状态改为 Idle），会在下一次 `prompt` 时带上。
- **模型/耗时**：`meta.model/effort` 来自 `request/header.header.config.model/reasoningEffort`（缺失时 `assistant/message.message.source.model` 可兜底 model）；若 DSH 未发出这些字段，则事件不带 meta。`duration_ms` 按插件观察到的 `turn/start` 到 `turn/end` 的墙钟时间计算，不是 DSH 的内部计时。
- **延迟与并发**：审批/提问各自独立长轮询；延后提问同时只提供一个问题，按周期轮询。若原生客户端与 WinIsland 同时处理同一请求，以 DSH 原生先到者为准（插件检测不到或 cancel 时静默收敛，不会重复写回）；若 WinIsland 上的答案在 DSH 原生超时/中止后到达，会被忽略并清理。
- **尺寸上限**：单条事件发送前压到 120 KiB（低于 WinIsland 128 KiB 请求体上限）；一轮累计助手文本上限约 60000 字符且 48000 UTF-8 字节（`turn.text` 展示最后一条非空助手消息）；prompt 文本 8000 字符/8000 字节；工具 arguments 超过 12000 字节不发送 `input`/`command`（标题仍有摘要）；`approval.reason` 限 4000 字符/4000 字节；每题文本限 8000 字符/16000 字节；一轮最多记录 64 个 `tool/call`。超限时 `fitEvent` 按需截断或整条丢弃，不发送超限请求。
- 子代理（`origin:'subagent'`）会话不显示；只有普通根会话进入 WinIsland。
- 若 WinIsland 未运行/连接被拒绝，事件被静默丢弃，审批/提问立即回退 DSH 原生，不阻塞 DSH 主流程；不会重试补发历史事件。
- 本插件的 `client.js` 注册了 `uiWorkspace`/`sessions` 客户端注入，但不会修改 DSH 的其他 UI 或设置；插件清单未包含 locale/icon 等展示元数据（本任务未要求，DSH 插件列表会使用默认展示）。

## 已对照的 DSH 源码事实

以下字段/行为直接读取自已安装的 `@deepseek-ai/dsh 0.3.0-rc.2` 打包源码（`resources/app.asar/dsh/node_modules/@deepseek-ai/...`）：

- `dsh-session/src/types.ts`：`SessionHeader`（`version,id,createdAt,cwd?,parentSession?,isSeeded,origin?,delegationDepth?,agentPreset?`，**无 title/model**）；`turn/start {turn}`；`turn/end {turn, reason}`，`reason.kind ∈ completed|aborted|blocked|error|max-tokens|interrupted|forked`，`error` 为 `{message,code,...}`；`assistant/message {turn,step,message,stream,...}`；`tool/call {turn,step,callId,name,arguments}`（`arguments` 是原始字符串）；`tool/result {turn,step,message,error?,meta?}`，`message.toolCallId`；`user/message` 的 `data` 是 `UserMessage{id,role,content,source}`。
- `dsh-llm/src/message.ts`：`MessageSourceMap.user = {kind:'user'}`；`UserMessage.content`/`AssistantMessage.content` 为 `ContentBlock[]`，可见文本块是 `{type:'text',text}`；`ToolResultMessage.toolCallId`；`source.kind==='tool'` 带 `callId`。
- `dsh-session-title/src/types.ts`：`session/title` 事件数据 `{title, messageSeqs, source}`。
- `dsh-llm/src/types.ts`/`call-config.ts`：`request/header.header.config` 是 `LlmCallConfig {provider, model, reasoningEffort?, temperature?, maxTokens?, stop?}`。
- `dsh-user-approval/src/types.ts`/`index.ts`：`approval/request(req: {agent, toolName, callId?, reason?, displayReason?, signal?}, next)`；返回词表 `'allowed-once' | 'rejected' | 'cancelled' | 'unavailable'`；`ApprovalService.decide` 会把中止的 signal 解析为 `'cancelled'`，异常/非法答案收束为 `'unavailable'`。
- `dsh-user-questions/src/types.ts`/`index.ts`：`user-questions/request(request:{questions, agent?, signal?, wait?})`，`AskUserQuestionItem {id, question, detail?, header?, options?:[{label,description?}], multiSelect?, intent?}`；返回 `{answers:[{id, selected:string[], custom?}]}`；`userQuestions.continued(agent)` 返回 `{callId, questions, state:'continued'}[]`；`userQuestions.answer(agent, callId, {answers})` 校验每题恰好一条。
- `dsh-client-ui-workspace/src/client/navigation.ts`/`index.ts`：`ctx.sessions.list.getSnapshot().byId[sessionId]` 与 `ctx.uiWorkspace.openSession(sessionId)` 与参考实现所用 API 一致；`dsh-client-ui-user-questions`/`dsh-client-ui-approval` 原生监听器在 signal 中止时会结束等待。
- `dsh-client-modules/src/index.ts`：`dsh.client` 清单要求 `exports["./client"]` 可解析到客户端入口（本包为 `./client.js`），`immediately:true` 为第一阶段注册。

WinIsland 侧契约来自 [crates/core/src/protocol.rs](../../crates/core/src/protocol.rs) 与 [crates/core/src/server.rs](../../crates/core/src/server.rs)：`connection.json` 字段、`x-winisland-token`、`POST /v1/events`（202 `{ok,accepted,duplicate,request_id?}`，400/422 `error.code`）、`GET /v1/requests/{id}/decision?wait_ms=`（200 Decision / 204 超时 / 404/410 / ≤120000ms）、`POST /v1/requests/{id}/cancel`（200 `{ok,expired}`）、`GET /v1/navigation?wait_ms=`（200 `{id,session_id,agent:"dsh",created_at}` / 204）、`POST /v1/navigation/ack {id}`（200 `{ok}`），以及 128 KiB 请求体上限。`Event`/`Decision`/`QuestionInfo`/`TurnInfo` 字段与本插件发送的结构逐项对齐。

## 测试

无第三方依赖，测试用 `node:test` + `node:http` + `node:fs`，全部使用临时目录、本地 mock WinIsland HTTP 服务、假 Cordis ctx / 假 DSH 服务，不需要真实 DSH 或 WinIsland 进程：

```powershell
# 在 packages/dsh-plugin 目录下；确保 node 为 v20+（本机 PATH 没有 node 时可使用完整路径）
node --test
# 等价于 package.json 的 scripts.test："node --test"
```

覆盖范围：

- `test/mapper.test.mjs`：纯映射/截断/`fitEvent`/`buildQuestionInfo`/`convertAnswers`/`mapApprovalDecision`；事件映射全部 kind、元数据、标题同步、子代理忽略、outcome 映射、尺寸预算。
- `test/transport.test.mjs`：`validateConnection`、`readConnection` 的 mtime 缓存与刷新、`postEvent` 202/422/超限/无效连接、`getDecision` 200/204/404/410/非法响应/AbortSignal、`cancelRequest`、`getNavigation`/`ackNavigation`。
- `test/host.test.mjs`：真实 HTTP 往返的事件序列与 token 认证；审批 `allow_once`/`deny`/`return_to_client`/`allow_always`/abort/无 call 信息/子代理/超长 arguments；连接文件缺失、连接被拒、事件 422、decision 500、请求 410/404 的快速回退；`apply` 缺少 config 的安全性。
- `test/questions.test.mjs`：单选/自填/多选/自由文本多题答案映射；204 超时继续轮询；intent/异常结构 `next()` 不发事件；不完整答案回退并 cancel；中止回退并 cancel；`return_to_client`；事件被拒/500 回退；延后提问的答案写回、`return_to_client` 不重复弹卡、快照变化取消旧卡并重新提供、子代理/非 continued/intent 过滤。
- `test/relay.test.mjs`：relay 按需领取导航、仅暴露 `{session, request_id}`、重复 GET 缓存、ack 单次性与上游 ack、长轮询期间目标到达、错误 Host/route/Origin/方法/请求体拒绝、CORS 预检、上游不可用快速 204、端口被占用不影响其他功能；`client.js` 在 `node:vm` 中的注册/开会话/focus/ack/会话缺失/204/占位符行为；真实 HTTP 的 client → relay → mock WinIsland 端到端。
- `test/prepare.test.mjs`：CLI 生成文件集合与内容、endpoint/route 替换、`config.json` 字段且不含 token、Windows 空格/中文路径、等号参数形式、非空目录需 `--force`、空目录/非目录、错误处理与不产生半成品、默认 `%LOCALAPPDATA%` 连接文件、相对目录；并动态加载生成目录的 `index.mjs` 做一次真实 attach 验证运行文件齐全。

**本任务未做的验证**：没有在真实运行的 DSH 桌面/Web profile 里安装并观察 UI 效果，也没有连接真实 WinIsland 应用进程或对其进行真实点击操作；上述行为均由本地 mock HTTP 服务按 WinIsland 契约响应，并结合已安装 DSH 源码字段核对。平台目标为 Windows（路径/引号/`%LOCALAPPDATA%` 按 Windows 处理）；Node 20 仅作为 `engines` 下限声明，实际用本机 Node v24.22.3 运行测试。

## 卸载与停用

```powershell
dsh plugin --profile web remove @winisland/dsh-plugin
# 或桌面客户端：
dsh plugin --profile desktop remove @winisland/dsh-plugin
```

然后重启对应 profile。之后可删除 `prepare.mjs` 生成的目标目录（例如 `%LOCALAPPDATA%\WinIslandData\dsh-plugin`）。停用/卸载后插件不再读取 `connection.json` 或发送任何事件；WinIsland 侧残留的待处理请求会在其 TTL 或 cancel 后过期。

## 归属与许可

本插件的目录结构、安装流程构思与协议对接方式**参考了岛仔（Daozai）的 MIT 许可集成 `reference/xiaotang-daozai/integrations/deepseek-harness/`**（`index.mjs`、`transport.mjs`、`navigation-client.js`、`prepare.mjs`、`package.json`、`cordis.patch.yml` 与 `docs/plugins/deepseek-harness.md`）。本实现为 WinIsland 独立编写，面向 WinIsland 的 HTTP 契约与已安装 DSH 0.3.0-rc.2 的真实事件字段重新设计，未复制其源码；在 `index.mjs`、`transport.mjs`、`relay.mjs`、`client.js`、`prepare.mjs` 文件头保留了归属说明。

参考项目 Daozai 的 MIT 许可声明：

```
MIT License

Copyright (c) 2026 小唐的Token and Daozai contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```
