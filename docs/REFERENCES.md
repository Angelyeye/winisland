# 参考项目与资料

> 本项目的体验基准、技术参考与协议来源。**使用边界**：Vibe Island 只作行为基准（闭源、ToS 禁止逆向，不使用其代码/资产/商标）；Open Island 为 GPL-3.0，只看思路、不复制代码；岛仔 Daozai 为 MIT，可复用并保留版权与许可声明。

## 1. 对标产品

| 项目 | 链接 | 性质 | 在本方案中的用途 |
|---|---|---|---|
| **Vibe Island** | [官网](https://vibeisland.app/zh/) · [Docs](https://vibeisland.app/zh/docs/) · [Changelog](https://vibeisland.app/zh/changelog/) | 闭源商业 macOS 应用（$19.99 一次性买断） | 功能域、交互、动效、用量与扩展体系的 1:1 体验基准（不复制资产） |

## 2. 开源参考项目

| 项目 | 链接 | 许可 | 在本方案中的用途 |
|---|---|---|---|
| **Open Island**（open-vibe-island） | [GitHub](https://github.com/Octane0411/open-vibe-island) · [v1.4.0](https://github.com/Octane0411/open-vibe-island/releases/tag/v1.4.0) | GPL-3.0 | macOS 开源替代；参考「hooks → socket → 状态 reducer → overlay」架构、Codex `app-server` / 深链、Antigravity 统一 hooks、用量与会话恢复做法；**不复制代码** |
| **岛仔 Daozai**（xiaotang-daozai） | [GitHub](https://github.com/Renly1994/xiaotang-daozai) · [插件文档](https://github.com/Renly1994/xiaotang-daozai/tree/main/docs/plugins) · [Codex 任务](https://github.com/Renly1994/xiaotang-daozai/blob/main/docs/plugins/codex-tasks.md) · [DeepSeek Harness](https://github.com/Renly1994/xiaotang-daozai/blob/main/docs/plugins/deepseek-harness.md) · [DSH 集成源码](https://github.com/Renly1994/xiaotang-daozai/tree/main/integrations/deepseek-harness) · [v0.6.77](https://github.com/Renly1994/xiaotang-daozai/releases/tag/v0.6.77) | MIT | Windows 外壳与分发经验（Rust + egui）、Codex hooks / 共享 App Server 适配器思路、DSH Cordis 插件与 `127.0.0.1` + token 本地传输；**可复用并保留声明** |

## 3. 上游协议与官方资料

| 资料 | 链接 | 用途 |
|---|---|---|
| Codex Hooks 文档 | [developers.openai.com/codex/hooks](https://developers.openai.com/codex/hooks) | Codex hooks 事件、信任与阻塞约定（需按实际版本核对） |
| Codex Hooks 运行范围 | [hooks-with-cloud-orchestration](https://developers.openai.com/codex/hooks#hooks-with-cloud-orchestration) | 本机命令 Hook 的适用范围 |
| DeepSeek Harness 开发文档 | [deepseek-harness.github.io](https://deepseek-harness.github.io/deepseek-harness/en/reference/) | Cordis 插件、`session/event`、`approval/request`、`user-questions/request`、`userQuestions` 服务 |

## 4. 在项目文档中的引用位置

- **README**：关键决策速览中的体验基准与参考项目。
- **PRD**：头部「体验基准 / 参考项目」、§1 背景、§4.1 能力矩阵说明、§9 合规。
- **TECH_DESIGN**：§0、§3（ADR-007）、§7.1（方案 B）、§8.1–§8.3 各 Agent 适配器、§8.4 跳转桥。
- **ROADMAP**：§2.1 Spike 说明、§11 参考与依据。

