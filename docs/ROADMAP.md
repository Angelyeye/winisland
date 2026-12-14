# Windows 版 Vibe Island — 分期计划

| 字段 | 内容 |
|---|---|
| 版本 | v0.1（草案） |
| 日期 | 2026-12-14 |
| 关联文档 | [PRD](./PRD.md)、[技术方案](./TECH_DESIGN.md) |
| 假设 | 1 名全职开发者，熟悉 Rust/TS；有设计支持更好 |
| 总量估算 | 单人全职 16–20 周（含 25% 缓冲）；两人并行 10–12 周 |

> 核心原则：**先验证最难的 4 件事，再做纵向切片，再横向铺功能。** 每两周一个可演示版本，每阶段都有明确的退出标准。

## 1. 里程碑总览

| 阶段 | 周次 | 主题 | 关键交付 | 退出标准（Gate） |
|---|---|---|---|---|
| Phase 0 | W1–W2 | 验证与冻结 | 4 个 Spike、协议 v1、仓库骨架、ADR、feature parity checklist | Spike 达到通过标准（或已记录降级方案）；范围冻结 |
| Phase 1 | W3–W6 | MVP 核心链路 | 岛壳 + 状态机 + DSH 完整链路 + Codex CLI 链路 + 声音/Toast + 基础设置 | 可日常使用（DSH 或 Codex），一次真实审批在岛内完成 |
| Phase 2 | W7–W10 | 体验对齐 | Plan/完成 Markdown、用量与提醒、跳转、Codex Desktop、Antigravity 只读、引导、打包签名 | 10–20 人私有 alpha；核心路径无阻塞缺陷 |
| Phase 3 | W11–W14 | 完整与打磨 | Antigravity 双向、后台任务、子 Agent、WSL、动效/主题、i18n、无障碍、性能 | 公开 beta；P0/P1 验收 ≥ 85% |
| Phase 4 | W15–W20 | 1.0 与生态 | SSH Remote、扩展（自定义 Agent/用量源/跳转规则）、Bark、自动更新、文档 | v1.0 发布；指标达标 |

## 2. Phase 0 — 验证与冻结（W1–W2）

**目标**：把“可能做不出来”的部分先做掉；冻结需求与协议，避免中期返工。

### 2.1 Spike 清单（每个 2–4 天）

| 编号 | 验证内容 | 通过标准 | 失败时的退路 |
|---|---|---|---|
| S1 灵动岛外壳 | Tauri 2 透明 stage：无边框、置顶、贴顶居中、不抢焦点、hover 展开、混合 DPI 双屏、全屏隐藏 | 100/150% DPI 双屏正常；焦点不被抢；展开 60 fps；可点击穿透 | 换 egui/WPF；或窗口随岛体 resize 的方案 B |
| S2 DSH 往返 | Cordis 插件拦截 `approval/request` 与 `user-questions/request`，岛内处理后回写；断连回退 | 真实审批“同意本次/拒绝”生效；提问回答生效；延迟提问可用 | 先只做状态 + 完成回复 + 跳原端审批 |
| S3 Codex 往返 | CLI hooks 阻塞审批 + rollout 解析；Desktop app-server/共享会话 | 至少一条路径完成一次真实审批；能读标题与用量窗口 | 先只做通知 + 跳转（参考 Daozai hook-only） |
| S4 终端跳转 | `WT_SESSION` 关联 + UI Automation / `wt focus-tab`；VS Code 扩展聚焦终端 | 多 tab/多窗口可定位；失败能降级应用激活 | v1 接受应用级激活 + 明确能力说明 |
| S5 Antigravity（贯穿 W3） | hook 配置路径、payload、能否双向审批/回答 | 至少能显示状态/步骤；对双向能力有明确结论 | 只读 + 跳转；设置页标注“需回原端处理” |

### 2.2 其他交付

- 冻结 **feature parity checklist**（以 PRD 的 FR 为底稿，逐条标注 P0/P1/P2 + 验收方式）。
- 冻结 **协议 v1**（事件信封、决策回执、错误码、版本）。
- 初始化 monorepo：`crates/{core,platform,helper,app}`、`web/`、`packages/{dsh-plugin,vscode-ext}`、`tests/fixtures`、CI（windows-latest）。
- ADR 落地（见 TECH_DESIGN §3）；品牌名称与视觉方向确认。
- 采集第一版真实 fixture（脱敏）：DSH 事件与审批、Codex hooks/rollout。

### 2.3 第一周逐日建议

- D1：仓库骨架、CI、Tauri hello + 无边框置顶窗口最小 demo。
- D2：S1 透明/不抢焦点/命中测试/多 DPI 原型。
- D3–D4：S2 DSH 插件（用一个假的本地 HTTP 服务模拟岛，先把协议跑通）。
- D5：S3 Codex hooks 采集 + rollout 解析原型。
- D6–D7：S4 Windows Terminal / VS Code 跳转可行性调研。
- D8–D10：补齐 fixture、写 ADR/协议、评审 Go/No-Go。

**Phase 0 退出标准**：S1 通过；S2 通过；S3 至少一条路径通过；S4 有明确结论；否则调整方案后再进 Phase 1。

## 3. Phase 1 — MVP 核心链路（W3–W6）

**目标**：先打通一条“从 Agent 事件到岛内处理”的纵向切片，做到每天可用。

### 交付物

- **岛壳**：贴顶居中的收起态灵动岛、悬停展开、卡片渲染、设置窗口基础、托盘、自启。
- **Core**：协议 + 事件总线 + reducer + SQLite 持久化 + 日志。
- **DSH 适配器**：状态（turn/start → turn/end）、审批、提问、完成回复、跳回（navigation client）。
- **Codex 适配器（CLI 优先）**：hooks 安装/卸载/健康；状态（UserPromptSubmit、Stop、SessionEnd、PermissionRequest）；审批（若 hooks 支持）；标题与用量粗读。
- **基础体验**：Toast、原创 8-bit 音效（至少 4 种事件）、静音、基础显示设置。
- **安装**：一键写入 hooks；保留用户原配置；卸载可还原。

### 周节奏建议

- W3：Core 协议/状态机 + 岛壳（用 mock 事件驱动 UI）。
- W4：DSH 适配器打通 + 审批/提问往返 + 跳回。
- W5：Codex hooks 适配 + hook helper + 安装/健康检查。
- W6：声音/Toast/基础设置 + 稳定性修复 + 内部 dogfood。

**退出标准**：连续 3 天用本产品处理自己真实的 DSH 或 Codex 任务；真实审批在岛内完成 ≥ 10 次；无重复卡片/丢审批；可录 2 分钟演示。

## 4. Phase 2 — 体验对齐（W7–W10）

### 交付物

- **卡片与内容**：完成卡 Markdown；Plan 预览（能审则审，否则跳原端）；子 Agent 嵌套（Codex/Antigravity）；工具步骤摘要。
- **健壮性**：审批队列、快捷键、重启恢复、超时/取消、去重。
- **Codex Desktop**：app-server 或共享会话 adapter；`codex://threads/<id>` 深链。
- **Antigravity（只读）**：hooks 安装、状态/步骤显示、用量；双向能力按 S5 结论推进。
- **用量与提醒**：Codex 5h/7d；Antigravity 配额；顶栏条；阈值告警（默认 80%）；重置倒计时；收起时显示用量；托盘用量。
- **跳转**：VS Code 扩展；WezTerm CLI；Windows Terminal 桥；DSH 跳回；兜底激活。
- **设置完善**：集成页（安装/状态/修复）、显示、通知、快捷键、关于（诊断导出）。
- **发布工程**：Velopack、代码签名、自动更新、崩溃恢复、引导页。

### 退出标准

- 10–20 名真实用户私有 alpha；核心路径（监控 → 审批/回答 → 完成 → 跳转）无阻塞缺陷。
- 支持矩阵：Codex（CLI + Desktop）、DSH（Web + Desktop）、Antigravity（至少只读）。
- 性能达标：空闲 CPU < 1%，内存 < 150 MB（Tauri），冷启动 < 1.5 s。

## 5. Phase 3 — 完整与打磨（W11–W14）

### 交付物

- Antigravity 双向（按协议）：审批、回答、额度多账号、模型/思考档、重置提醒（可得时）。
- 后台任务/端口（进程树 + `GetExtendedTcpTable`，一键打开/停止）。
- 子 Agent 完整生命周期、Agent Team 归并、失败/中断状态。
- **WSL2**：在 WSL 内接入；Windows Terminal 跳转。
- 动效/材质打磨：Acrylic/Mica、圆角、展开弹簧、卡片 stagger、减弱动画、高对比度。
- 会话切换器、静默规则、Glance 模式、后续提醒、自定义音效、快速静音。
- i18n（zh-CN/en）、无障碍（UIA 名称、键盘可达）。
- 性能与稳定性：24 h 浸泡、内存优化、崩溃恢复、诊断导出。

### 退出标准

- P0/P1 验收 ≥ 85%；未支持项在 UI 明确标注。
- 公开 beta 50–200 人；崩溃率 < 0.2%/会话；审批成功率 ≥ 99.5%。

## 6. Phase 4 — 1.0 与生态（W15–W20）

### 交付物

- **SSH Remote**：远程 helper、自动重连、多主机、按主机选择 Agent（P2）。
- **扩展**：自定义 Agent 协议 + manifest；自定义用量源（New API / 脚本推送）；自定义跳转规则（URL scheme + JSON）；开发者文档（P2）。
- **iPhone（Bark）**：推送、加密、自建 server、仅在离开电脑时推（P2）。
- **Codex 重置卡**（可公开获取时）；用量重置提醒增强（P2）。
- 自动更新稳定通道、许可/试用（若商业化）、隐私政策/条款、文档站、changelog。
- 发布 v1.0；收集指标并回顾。

### 退出标准（v1.0 DoD）

- P0/P1 全部通过；P2 按计划完成或明确延期。
- Win10 22H2 / Win11 23H2 / 24H2、3 种 DPI、双屏、全屏、中文 IME、减弱动画场景通过。
- 首装 5 分钟内完成一次真实审批；24 h 浸泡无泄漏。

## 7. 砍需求顺序（若延期）

按此顺序砍，不要砍 P0 的可靠性：

1. SSH Remote（P2）
2. 自定义 Agent / 用量源 / 跳转规则（P2）
3. Bark iPhone 通知（P2）
4. Codex 重置卡、部分用量提醒档位（P2）
5. 后台任务/端口（P1，可延后到 1.1）
6. Antigravity 审批/回答（保留只读 + 跳转）

**绝不能砍**：fail-open、审批回执可靠性、重启恢复、不抢焦点、多 DPI 正确性、隐私与合规。

## 8. 人力与并行方式

| 配置 | 预计周期 | 分工建议 |
|---|---|---|
| 1 人全职 | 16–20 周 | 按上述阶段顺序；UI 与 Core 交替推进 |
| 2 人 | 10–12 周 | A：Rust Core + 三个适配器 + 跳转；B：前端 UI/动画 + 设置/引导/打包 |
| 2 人 + 兼职设计 | 9–11 周 | 设计提前出 tokens/组件；QA 在 Phase 2 起介入 |

## 9. 风险缓冲与检查点

- 每阶段末做一次 **Go / No-Go**：对照退出标准；不达标先补，不带病进入下一阶段。
- 预留 25% 缓冲（已含在 16–20 周内）；上游协议变更导致返工时启用。
- 每周记录：已完成 / 下周 / 阻塞 / 风险变化；更新本文件。

## 10. 完成定义（DoD，每个功能）

- 在 Win10 22H2 与 Win11 24H2 可用；至少测试 100%/150% DPI 与中文 IME。
- 不抢焦点；键盘可达；减弱动画生效。
- 字符串已 i18n；不新增默认遥测；日志脱敏。
- 有对应 fixture/单测；错误路径有降级与提示。
- 文档（用户指南 + changelog）同步更新。

## 11. 参考与依据

- Vibe Island：[官网](https://vibeisland.app/zh/)、[Docs](https://vibeisland.app/zh/docs/)、[Changelog](https://vibeisland.app/zh/changelog/)
- Open Island：[GitHub](https://github.com/Octane0411/open-vibe-island)（GPL-3.0，仅借鉴思路）
- 岛仔 Daozai：[GitHub](https://github.com/Renly1994/xiaotang-daozai)、[插件文档](https://github.com/Renly1994/xiaotang-daozai/tree/main/docs/plugins)、[DSH 集成](https://github.com/Renly1994/xiaotang-daozai/tree/main/integrations/deepseek-harness)（MIT）
- 完整的参考清单与使用边界：[docs/REFERENCES.md](./REFERENCES.md)
