# Contributing to WinIsland

感谢你愿意改进 WinIsland！这是一个面向 Windows 的开源项目，欢迎 issue、
设计建议、Agent 协议样本与 pull request。

## 开发环境

- Windows 10 22H2+ / Windows 11 x64
- Rust stable（MSVC 工具链，`rustup default stable-msvc`）
- Node.js 20+（`node --test`、Vite 7）
- WebView2 Runtime（Windows 11 自带；Win10 可安装 Evergreen Runtime）
- Visual Studio Build Tools（C++ 与 Windows SDK）

## 本地命令

```powershell
# 依赖与前端构建
cd web; npm ci; npm run build; cd ..

# Rust 全部测试（core / helper / app integrations）
cargo build -p winisland-hook
New-Item -ItemType Directory -Force crates/app/binaries | Out-Null
Copy-Item target/debug/winisland-hook.exe crates/app/binaries/winisland-hook-x86_64-pc-windows-msvc.exe -Force
cargo test --workspace --all-targets

# DSH 插件测试
cd packages/dsh-plugin; node --test

# 本地开发运行（读取 web/dist）
cargo run -p winisland
# 或者完整发布流程（NSIS 安装包 + 便携 zip）
pwsh scripts/prepare-release.ps1

# 一次跑完所有检查
pwsh scripts/check.ps1
```

调试时建议设置 `WINISLAND_DATA_DIR=<临时目录>` 隔离 `state.db` 与设置；
设置 `CODEX_HOME=<临时目录>` 可避免测试安装 hooks 时改动真实的 Codex 配置。
helper 用 `WINISLAND_HELPER=<路径>` 覆盖。

## 代码地图

| 区域 | 位置 | 说明 |
|---|---|---|
| 协议与 reducer | `crates/core/src/protocol.rs`, `state.rs` | 纯逻辑，任何行为变化都先改 reducer 并补测试 |
| 存储与用量 | `store.rs`, `usage.rs` | SQLite schema、告警状态机 |
| 本地服务 | `server.rs`, `engine.rs` | 回环 HTTP / 命名管道 / 事件广播 / 导航 |
| 适配器 | `adapters/` | Codex / Antigravity hooks 合并与还原、rollout 用量解析 |
| Helper | `crates/helper/src/main.rs` | Codex / Antigravity hook 事件映射与 stdout 回执 |
| 桌面壳 | `crates/app/src/` | Tauri 窗口、托盘、命令、集成状态编排 |
| 前端 | `web/src/` | React 界面、i18n、状态、演示数据 |
| DSH 插件 | `packages/dsh-plugin/` | Cordis host + 导航 relay + Web 客户端 |

## 约定

- **行为改动必须有测试**：reducer / 协议 / 适配器 / helper 的改动补充对应
  Rust 单测；插件改动补充 `node --test`；UI 至少通过 `tsc --noEmit` 与构建。
- **Hooks 必须 fail-open**：WinIsland 没开、崩溃或超时不能阻止 Agent 运行。
- **不抢焦点、不出网**：新的本地通信必须限制在回环/当前用户；不要引入默认
  遥测或把对话内容写到日志。
- **保留用户配置**：任何写 Agent 配置的代码必须只管理自己的条目，先备份、
  原子写，遇到无法安全解析的文件直接拒绝并告知用户。
- **合规**：不要复制 Open Island（GPL）或 Vibe Island 的任何代码/资产；
  参考 Daozai（MIT）时保留归属（见 `THIRD_PARTY_NOTICES.md`）。
- 提交信息使用 conventional commits（`feat(scope): ...`、`fix(scope): ...`）。
- 新增用户可见文案请同时更新 `web/src/i18n.ts` 的 `zh` 与 `en`。

## 提交 Pull Request

1. Fork 并从 `main` 开分支；
2. 确保 `pwsh scripts/check.ps1` 通过（Windows 上）；
3. 在 PR 描述里说明动机、行为变化、测试证据与已知限制；
4. 涉及界面的改动请附截图（可用 `web` 的演示模式：`npm run build` 后用
   `npm run preview` 打开 `/?expanded&tab=sessions`，或直接跑桌面应用）。

## 报告问题

请附上：WinIsland 版本、Windows 版本、相关 Agent 与版本、复现步骤、期望与
实际结果；诊断信息可取自 `%LOCALAPPDATA%\WinIslandData\logs\`（发送前请自行
检查是否包含敏感路径）。安全问题请遵循 [SECURITY.md](./SECURITY.md)。
