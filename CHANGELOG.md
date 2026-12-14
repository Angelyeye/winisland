# Changelog

All notable changes to WinIsland are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.1.0] — 2026-12-15

First public developer preview of the Windows control island for AI coding
agents. Supports Codex, Antigravity and DeepSeek Harness.

### Added

- **Island shell (Tauri 2 + WebView2 + React 19)**: top-edge, horizontally
  centred pill; hover to expand; delayed collapse; pin; dark glass theme;
  reduced-motion support; Chinese and English UI.
- **Windows behaviour**: `WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST`,
  focus is preserved while clicking island controls and temporarily lent to
  text inputs; tray icon; single instance; launch-at-sign-in; rotating log
  files; WebView2 data stored under the WinIsland data folder.
- **Session cards**: idle / working / waiting approval / waiting question /
  waiting plan / done / error / interrupted; unread markers; elapsed time;
  current step; model and effort; subagent count; archived/dismissed cards.
- **Approvals in the island**: allow once, always allow (when offered), deny
  with optional feedback, return to native client; command folding, reason and
  a display-only risk hint.
- **Questions in the island**: single/multi-select, custom text, multi-question
  wizard, submit answers, return to native; DSH deferred questions.
- **Plan review**: sanitized Markdown body, approve, reject with feedback,
  return to native.
- **Completed replies**: sanitized Markdown rendering with expand/collapse.
- **Usage panel**: per-provider/account windows with bars, reset countdowns,
  staleness and alert rules. Codex 5h/7d limits are read from local rollout
  transcripts (read-only). The alert state machine supports a default 80 %
  tier, up to six tiers in 10–95 %, 100 % always, reset notices, at-most-once
  semantics and persistence across restarts.
- **Integrations page**: detects Codex / Antigravity / DeepSeek Harness,
  installs/updates/uninstalls WinIsland's managed hooks for Codex and
  Antigravity while preserving every other hook, backs up the previous config
  (`*.winisland.bak`), refuses to rewrite commented/HuJSON files, and explains
  the plugin flow for DeepSeek Harness.
- **`winisland-hook.exe`**: console-less, fail-open hook helper. Codex events
  (SessionStart, UserPromptSubmit, PreToolUse, PostToolUse, PermissionRequest,
  Stop, Interrupt, SessionEnd) including blocking approval round-trips via the
  documented `hookSpecificOutput` contract. Antigravity events (SessionStart,
  PreInvocation, PreToolUse, PostToolUse, Stop) with pass-through JSON.
- **DSH plugin** (`@winisland/dsh-plugin`): Cordis host plugin that reports
  session/tool/turn events, intercepts approvals and questions, handles
  deferred questions, and falls back to native handling when disconnected;
  host-side navigation relay + web client that opens the matching session;
  `prepare.mjs` generator and 58 automated tests.
- **Local core (`winisland-core`)**: protocol v1, pure reducer with
  idempotent request handling, SQLite persistence and restart recovery,
  loopback HTTP (`127.0.0.1`, random port and 64-hex token, long-polling),
  per-user named pipe, usage alert state machine and navigation queue.
- **Documentation**: README with preview screenshots, user guide, PRD,
  technical design, roadmap, references and third-party notices.
- **CI & release tooling**: GitHub Actions checks, tag-triggered release build,
  NSIS installer and portable ZIP scripts.

### Known limitations

- Codex hooks must be trusted in `/hooks` (or Settings → Hooks) after install;
  Codex questions/plans are not available through hooks and remain native.
- Antigravity cannot receive decisions through hooks; approvals and answers
  stay in the Antigravity UI. Only status, tool steps and completion appear.
- Codex usage comes from local rollout files; Antigravity and DSH usage
  collectors and multi-account switching are not wired yet.
- Terminal/tab-precise jump bridges (Windows Terminal, VS Code extension) are
  not included yet; Codex deep link, DSH page navigation and Antigravity window
  activation work.
- Windows toast notifications, full-screen auto-hide, WSL, SSH Remote, Bark and
  the extension system are planned (see `docs/ROADMAP.md`).
- Windows builds are currently unsigned; SmartScreen warnings are expected
  until code-signing certificates are configured.

