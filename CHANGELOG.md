# Changelog

All notable changes to WinIsland are documented here.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.7.1] — 2026-12-15

### Changed

- After "Check for updates" reports the app is up to date, the **Check for
  updates** button is shown again so users can re-run the check without
  reopening the page.
- Code-quality cleanup from `cargo clippy --workspace --all-targets`:
  replaced manual modulo checks with `is_multiple_of`, used `sort_by_key`
  with `Reverse`, simplified a helper assertion, and strengthened the
  diagnostics HTTP test with explicit status assertions (no behavior change).

## [0.7.0] — 2026-12-15

### Added — one-click update download & launch installer

- **Download update** button in Settings → About when a newer release is
  available: streams the official GitHub Release asset
  `WinIsland_<version>_x64-setup.exe` (version strictly `digits/dots`,
  max 24 chars; URL built only from the project's release download prefix)
  into `<data_dir>/updates/` with 64 KiB chunks and throttled
  `winisland://update-progress` events (`downloaded`, `total`, `percent`,
  `done`) that drive a live **下载中 N%…** label.
- **Safety checks**: HTTPS via native-tls/SChannel; Content-Length and
  final-size checks; hard 128 MiB cap when length is unknown; at least 1 MB;
  file must start with the PE `MZ` header; writes to a `.part` file then
  renames. `install_update` only accepts a `WinIsland_*_x64-setup.exe`
  directly inside `<data_dir>/updates/`, re-checks `MZ`, then launches the
  NSIS installer and exits WinIsland (~400 ms later). No silent/unattended
  install; the user clicks **启动安装程序** and the normal setup wizard runs.
- **UI states**: checking → up to date / update available (white primary
  "Download vX" + Releases link) → downloading percentage → downloaded
  ("installer is ready") with **Run installer**; demo mode simulates progress
  and shows a "Demo mode" toast instead of launching anything.

### Verified

- URL/version validation unit test; live ignored probe downloaded the real
  v0.6.0 installer from GitHub (3,757,530 bytes, valid `MZ`, 5.78 s).
- Browser DOM interaction via Edge CDP confirmed all demo states:
  check → `发现 v0.6.1 · 查看发布` → `下载更新 v0.6.1` → `下载中 34%…` →
  `下载完成，安装程序将启动` + `启动安装程序` → demo-mode toast.
- Still open: Authenticode signing (SmartScreen may warn for the downloaded
  installer) and unattended/silent install.

## [0.6.0] — 2026-12-15

### Added — first-run onboarding in the empty state

- When the Sessions tab is empty and none of the detected integrations is
  installed, the Vibe Island styled empty state now explains that no agent is
  connected and shows a white primary CTA **Connect an agent →** (接入 Agent →)
  that switches straight to the Settings tab.
- If at least one integration is connected but no session is active, a subtle
  ghost **Open settings** link is shown instead.
- Demo preview supports `?empty=1&firstrun=1` to render the onboarding state;
  screenshot added to `docs/assets/preview-onboarding.png` and README gallery.
- Republished VSIX now carries the updated extension README (real integrated
  terminal reveal verification).

## [0.5.0] — 2026-12-15

### Added — user-initiated update check

- **Check for updates** (Settings → About → Updates): a new Tauri command
  `check_for_update` **only when the user clicks the button** (no background
  polling, no silent install) requests
  `https://github.com/Angelyeye/winisland/releases/latest` and follows the
  302 redirect to `/releases/tag/<tag>` to learn the latest version. This
  avoids the unauthenticated GitHub REST API's shared-IP rate limit (observed
  HTTP 403 in real testing), returns current/latest version, availability and
  the release page URL.
- Rust implementation uses `ureq` + `native-tls` (Windows SChannel), with
  connect/read timeouts (5 s / 10 s) and pure version comparison
  (`v`-prefix, `major.minor[.patch]`, pre-release suffixes ignored). Network
  or API errors surface as a friendly retry hint; only project GitHub URLs
  from the API response are opened.
- UI: About row shows a "Check for updates" button, a green "Up to date · vX"
  state, or a white primary "vX available · View release" button that opens
  the release page through the restricted `open_external` command. Demo mode
  simulates an up-to-date result.
- Tests: version parsing/comparison unit test plus an `#[ignore]` live probe
  (verified redirect resolution: current 0.5.0 → latest tag 0.4.1 before the
  0.5.0 release was published).

### Verified — real VS Code integrated terminal reveal

- Two-pass real VS Code 1.150.0 E2E (isolated profile, real WinIsland core):
  without terminals the target was acknowledged with
  `no terminal available ... acknowledging target without switching`; after
  opening a real integrated terminal with `Ctrl+Shift+\`` a second Codex
  target was delivered and the OutputChannel logged
  `terminal "cmd" (matched by only-terminal); revealing terminal` followed by
  `acknowledged`. A desktop capture confirmed the bottom terminal panel was
  displayed and the WinIsland capsule showed "1 个会话工作中".
- Still open: multi-terminal cwd/name priority, non-empty
  `VSCODE_IPC_HOOK_CLI` multi-window precise routing, other VS Code-family
  IDEs, non-Windows.

## [0.4.1] — 2026-12-15

### Changed — closer to Vibe Island's capsule and panel

- Collapsed capsule now mirrors the reference hero island: the pixel prompt
  stays green across states (pulsing for working/waiting, red for errors),
  and the right-hand pending indicator is a compact numeric green chip
  instead of a wide orange label. The summary text already states what is
  waiting, so the capsule reads `>_  N 项待处理  •••  [N]`.
- Expanded panel and cards were darkened slightly (panel `#131314 → #0b0b0c`,
  cards `rgba(28,28,29,.78)`, softer dot grid) to sit closer to Vibe
  Island's near-black control panel observed in its live demo.
- Demo screenshots regenerated for the new capsule and panels.

### Verified

- Real Tauri window end-to-end click: a live `approval_request` event rendered
  the Vibe Island styled approval card; a real mouse click (Win32
  `SetCursorPos`/`mouse_event`) on the green **允许一次** button produced
  `{"decision":"allow_once"}` on the local decision API, the pending list was
  cleared and the card switched to **工作中**.

## [0.4.0] — 2026-12-15

### Changed — Vibe Island visual & motion language

- **Full UI restyle** to match <https://vibeisland.app/zh/>: warm charcoal
  (`#111111`) dot-grid canvas; near-black floating capsule island (no longer
  flush to the top edge); terminal-window panels with red/yellow/green window
  dots; dark translucent cards; `$` command blocks and `#` request titles.
- **Self-hosted fonts** (`web/public/fonts/`): Departure Mono and Geist Pixel
  Square for the brand, section titles and labels; JetBrains Mono for body and
  code (CJK falls back to the system UI font). Licenses are bundled and listed
  in `THIRD_PARTY_NOTICES.md`; preloaded in `index.html`.
- **Vibe Island status palette**: idle green `#4ade80`, working blue
  `#60a5fa`, approval orange `#fb923c`, question cyan `#22d3ee`, plan purple
  `#c084fc`, error red `#f87171`, interrupted grey, terracotta accent
  `#d97757`. Pixel status dots, square agent badges, terminal-style buttons
  (green Allow, red-tinted Deny, white primary), pixel switches/sliders.
- **Motion**: spring panel/pill/toast entrances
  (`cubic-bezier(.175,.885,.32,1.1)`), left-to-right active-tab fill, blinking
  brand cursor `WINISLAND_`, pulsing working/waiting dots, staggered card
  entrance, hover lift on buttons; all disabled by "Reduce motion".
- **Original pixel-island icon set**: `scripts/gen_icons.py` now draws a
  charcoal tile with terracotta sun, green pixel island/palm and blue water
  (app icon, tray icon, installer icons and `favicon.png`); the in-app SVG
  logo and collapsed-island pixel prompt were redrawn to match.
- The theme lives in `web/src/vibe-theme.css` on top of the layout stylesheet;
  release builds now clean the app crate so the fresh frontend/fonts/icons are
  always embedded.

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
- **DeepSeek Harness usage/cost**: reads the cost-tracker plugin ledger at
  `$DSH_HOME/storages/cost-tracker-records.json` (read-only) and shows rolling
  24-hour / 7-day spend in CNY, token totals and call counts. Missing, empty
  or corrupt ledgers are ignored; no percentage alerts fire for spend windows.
- **About links**: the settings About section opens the GitHub repository,
  Releases page and issue tracker through a restricted `open_external`
  command (only `https://github.com/Angelyeye/winisland...` URLs allowed).
- **Antigravity quota usage**: a new read-only adapter runs the official
  `agy.exe usage --json` subcommand (CLI ≥ 1.5.22) on a 60 s blocking cadence
  with a hard 10 s timeout and shows Gemini 5h/7d plus Claude/GPT 5h/7d used
  percentages as `antigravity-cli` snapshots. Missing/old CLIs, timeouts and
  signed-out accounts are skipped silently and retried after ~8 s.
- **Local diagnostics & navigation API**: `POST /v1/navigation/request`
  (`{session_id}`) lets local scripts ask WinIsland to switch back to a
  session; `GET /v1/diagnostics` returns editor-bridge counters (polls, polls
  with IPC, matches, acks, queue lengths, last IPC) for support and E2E tests.
  Both are token-protected on the loopback listener.
- **Real VS Code host E2E**: WinIsland 0.3.0 was verified in a real VS Code
  1.150.0 window with the installed extension — activation log, long-polling,
  delivery of a queued Codex target by cwd fallback, and ack were all
  observed. The extension host's `VSCODE_IPC_HOOK_CLI` was empty in that
  launch, so routing fell back to first-polling-window + cwd/name matching
  (documented limitation for multi-window use).
- **Integrations page**: detects Codex / Antigravity / DeepSeek Harness,
  installs/updates/uninstalls WinIsland's managed hooks for Codex and
  Antigravity while preserving every other hook, backs up the previous config
  (`*.winisland.bak`), refuses to rewrite commented/HuJSON files, and explains
  the plugin flow for DeepSeek Harness.
- **Windows system notifications**: toasts for new approvals/questions/plans,
  completed turns and agent errors (localized zh/en), with a settings toggle.
- **Full-screen awareness**: the island hides itself while another app covers
  the monitor, pauses sound cues and auto-expand, then restores afterwards.
- **VS Code family jump extension** (`packages/vscode-ext`): a zero-dependency
  VS Code/Cursor/Windsurf/Antigravity IDE extension that long-polls
  `/v1/editor/navigation` with the window's `VSCODE_IPC_HOOK_CLI`, reveals the
  matching terminal and acknowledges. Ships with a dependency-free VSIX builder
  and 60 automated tests (real CLI install into an isolated profile verified).
- **Silent rules**: settings-managed keywords (title, prompt, tool, step,
  error) hide matching sessions everywhere and suppress their sounds and
  toasts, consistently in the UI and the backend notification task.
- **Archived sessions section**: archived cards can be expanded and restored
  from the Sessions tab (`get_archived_sessions` command).
- **Global shortcut**: `Ctrl+Alt+I` toggles the island from any window (via
  `tauri-plugin-global-shortcut`).
- **Quiet hours**: a configurable local-time window (wraps past midnight) that
  suppresses sound cues, auto-expand and Windows toasts while still showing
  request cards; the island tracks and broadcasts the effective quiet state.
- **Glance completion mode**: completions stay quiet (no completion sound or
  toast) and surface as a pale green pill state / green dots instead.
- **Quick session switcher**: `Ctrl+Alt+O` expands the island and opens a
  searchable palette (title / project / model / prompt filter, arrow keys,
  Enter to jump, Esc to close) that briefly takes keyboard focus for typing.
- **Terminal activation fallback**: Codex / Antigravity CLI sessions running
  in Windows Terminal (`WT_SESSION`), WezTerm (`WEZTERM_PANE`, pane-level via
  `wezterm cli activate-pane`) or classic consoles are brought to the
  foreground when a precise bridge is unavailable; Codex Desktop deep links
  remain the default for desktop sessions.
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
- Codex usage comes from local rollout files, DSH usage from the local
  cost-tracker ledger, and Antigravity quota from the official CLI
  (`agy.exe usage --json`, ≥ 1.5.22). Multi-account switching is not wired
  yet, and the Antigravity probe can miss a refresh when the CLI exceeds its
  10 s cap (it retries after ~8 s).
- Terminal/tab-precise jump bridges (Windows Terminal, VS Code extension) are
  partially available: the VS Code extension is included and Windows Terminal
  / WezTerm / conhost get app-level activation fallback, but selecting a
  specific Windows Terminal tab via UI Automation is not implemented yet.
- WSL, SSH Remote, Bark, custom-agent extensions, quiet hours, Glance mode and
  automatic updates are planned (see `docs/ROADMAP.md`).
- Windows toasts in unpackaged/dev runs depend on Windows' toast registration
  rules; installed builds (Start Menu shortcut) are the supported path.
- Windows builds are currently unsigned; SmartScreen warnings are expected
  until code-signing certificates are configured.
