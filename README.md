# WinIsland（暂定代号）— Windows 版 Vibe Island 项目文档

> 目标：在 Windows 上 1:1 对齐 Vibe Island 的功能域与体验（不复制资产），Agent 只支持 **Codex**、**Antigravity**、**DeepSeek Harness**。

## 文档地图

- [PRD：产品需求文档](./docs/PRD.md)
- [技术方案](./docs/TECH_DESIGN.md)
- [分期计划](./docs/ROADMAP.md)
- [参考项目与资料](./docs/REFERENCES.md)

## 关键决策速览

- 产品形态：屏幕顶部居中的灵动岛（贴顶固定），展开为向下延展的面板
- 平台：Windows 10 22H2+ / Windows 11 x64，后续 ARM64
- 技术栈：Rust 核心 + Tauri 2 / WebView2 前端（备选：Rust + egui）
- 本地协议：命名管道（exe helper）+ 127.0.0.1 HTTP + 每次安装随机 token（JS 插件）
- 体验基准：Vibe Island 1.0.57；可参考 Open Island（GPL-3.0，只看思路）、岛仔 Daozai（MIT，可复用并保留声明）
- 三个 Agent：Codex（hooks + rollout + app-server）、Antigravity（统一 hooks）、DeepSeek Harness（Cordis 插件）
- 首版周期：单人全职约 16–20 周；两人并行约 10–12 周

> 生成日期：2026-12-14。本文档为初稿，Phase 0 验证结束后更新为 v1.0。
