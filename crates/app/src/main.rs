#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! WinIsland desktop shell.
//!
//! Responsibilities:
//! * own the engine + local service (loopback HTTP for plugins, named pipe for hooks);
//! * create and position the top-edge island window with Windows-specific styles;
//! * forward snapshots to the React UI and execute user commands (decide, jump, ...);
//! * tray icon, single instance, logging.

mod integrations;
mod platform;

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use tauri_plugin_global_shortcut::{Code, Modifiers, Shortcut, ShortcutState};
use winisland_core::engine::{AppSnapshot, Engine};
use winisland_core::protocol::Decision;
use winisland_core::server::LocalServer;
use winisland_core::state::{DecideOutcome, PendingKind, SessionStatus};
use winisland_core::AgentSource;
use winisland_core::paths;

const EVENT_SNAPSHOT: &str = "winisland://snapshot";
const EVENT_EXPANDED: &str = "winisland://expanded";
const EVENT_QUIET: &str = "winisland://quiet";
const EVENT_SWITCHER: &str = "winisland://switcher";
const EVENT_UPDATE_PROGRESS: &str = "winisland://update-progress";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct UiPrefs {
    /// Logical pixels between the screen's top edge and the island.
    top_offset: i32,
    /// Height of the expanded panel in logical pixels.
    panel_height: u32,
    /// Windows toast notifications for new requests / completions / errors.
    notifications: bool,
    /// UI language ("zh" or "en"), used for system notification copy.
    language: String,
    /// Case-insensitive keywords: matching sessions are hidden, silent and never toast.
    #[serde(default)]
    silent_rules: Vec<String>,
    /// Do-not-disturb window in local minutes since midnight.
    #[serde(default)]
    quiet_hours_enabled: bool,
    #[serde(default)]
    quiet_start_minute: u32,
    #[serde(default)]
    quiet_end_minute: u32,
    /// Glance mode: completions stay quiet and only show a pale green dot.
    #[serde(default)]
    glance: bool,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self {
            top_offset: 0,
            panel_height: 640,
            notifications: true,
            language: "zh".to_string(),
            silent_rules: Vec::new(),
            quiet_hours_enabled: false,
            quiet_start_minute: 22 * 60,
            quiet_end_minute: 7 * 60,
            glance: false,
        }
    }
}

impl UiPrefs {
    fn sanitized(mut self) -> Self {
        self.top_offset = self.top_offset.clamp(0, 48);
        self.panel_height = self.panel_height.clamp(420, 900);
        if self.language != "en" {
            self.language = "zh".to_string();
        }
        let mut rules: Vec<String> = Vec::new();
        for rule in self.silent_rules.drain(..) {
            let cleaned: String = rule.trim().chars().take(80).collect();
            if cleaned.is_empty() {
                continue;
            }
            let lower = cleaned.to_lowercase();
            if rules.iter().any(|existing| existing.to_lowercase() == lower) {
                continue;
            }
            rules.push(cleaned);
            if rules.len() >= 50 {
                break;
            }
        }
        self.silent_rules = rules;
        self.quiet_start_minute %= 1440;
        self.quiet_end_minute %= 1440;
        self
    }
}

struct AppState {
    engine: Arc<Engine>,
    data_dir: PathBuf,
    expanded: AtomicBool,
    input_active: AtomicBool,
    /// True while the island was hidden automatically (fullscreen foreground).
    auto_hidden: AtomicBool,
    prefs: std::sync::Mutex<UiPrefs>,
    server: std::sync::Mutex<Option<LocalServer>>,
    _log_guard: tracing_appender::non_blocking::WorkerGuard,
}

fn load_prefs(data_dir: &std::path::Path) -> UiPrefs {
    std::fs::read_to_string(data_dir.join("prefs.json"))
        .ok()
        .and_then(|raw| serde_json::from_str::<UiPrefs>(&raw).ok())
        .unwrap_or_default()
        .sanitized()
}

fn save_prefs(data_dir: &std::path::Path, prefs: &UiPrefs) -> Result<(), String> {
    let path = data_dir.join("prefs.json");
    let tmp = data_dir.join("prefs.json.tmp");
    let data = serde_json::to_vec_pretty(prefs).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, data).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

// ---------------------------------------------------------------------------
// Tauri commands
// ---------------------------------------------------------------------------

#[tauri::command]
fn get_snapshot(state: State<'_, AppState>) -> AppSnapshot {
    state.engine.snapshot()
}

#[tauri::command]
fn decide(state: State<'_, AppState>, decision: Decision) -> serde_json::Value {
    match state.engine.decide(decision) {
        DecideOutcome::Resolved { session_id, decision, .. } => {
            serde_json::json!({ "status": "resolved", "session_id": session_id, "decision": decision })
        }
        DecideOutcome::Duplicate { session_id, record } => serde_json::json!({
            "status": "duplicate", "session_id": session_id, "decision": record.to_decision()
        }),
        DecideOutcome::NotFound => serde_json::json!({ "status": "not_found" }),
        DecideOutcome::Invalid { session_id, reason } => {
            serde_json::json!({ "status": "invalid", "session_id": session_id, "reason": reason })
        }
    }
}

#[tauri::command]
fn mark_read(state: State<'_, AppState>, session_id: String) -> Option<AppSnapshot> {
    state.engine.mark_read(&session_id)
}

#[tauri::command]
fn archive_session(state: State<'_, AppState>, session_id: String, archived: bool) -> Option<AppSnapshot> {
    state.engine.archive(&session_id, archived)
}

#[tauri::command]
fn dismiss_session(state: State<'_, AppState>, session_id: String) -> AppSnapshot {
    state.engine.dismiss(&session_id)
}

#[tauri::command]
fn get_archived_sessions(state: State<'_, AppState>) -> Vec<winisland_core::Session> {
    state.engine.archived_sessions()
}

#[tauri::command]
fn set_island_expanded(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    expanded: bool,
    height: Option<u32>,
) -> Result<(), String> {
    let mut prefs = state.prefs.lock().map_err(|_| "prefs lock poisoned".to_string())?.clone();
    if let Some(h) = height {
        prefs.panel_height = h.clamp(420, 900);
    }
    platform::position_island(&window, expanded, prefs.panel_height, prefs.top_offset);
    state.expanded.store(expanded, Ordering::SeqCst);
    Ok(())
}

/// Temporarily allow the island to take keyboard focus while the user types
/// a custom answer / feedback, then restore no-activate behaviour.
#[tauri::command]
fn set_input_mode(window: tauri::WebviewWindow, state: State<'_, AppState>, active: bool) -> Result<(), String> {
    platform::apply_island_styles(&window, !active);
    state.input_active.store(active, Ordering::SeqCst);
    if active {
        let _ = window.set_focus();
    }
    Ok(())
}

#[tauri::command]
fn jump_to_session(state: State<'_, AppState>, session_id: String) -> serde_json::Value {
    let snapshot = state.engine.snapshot();
    let Some(session) = snapshot.sessions.iter().find(|s| s.id == session_id) else {
        return serde_json::json!({ "status": "not_found" });
    };
    if session.agent != AgentSource::Dsh {
        // Sessions running in a VS Code family integrated terminal are routed
        // to the editor extension through the editor navigation queue.
        let target = state.engine.request_navigation(&session_id);
        if let Some(target) = target {
            if target.ipc_hook.is_some() {
                return serde_json::json!({ "status": "queued_editor", "id": target.id });
            }
        }
    }
    let env = &session.env;
    let wezterm_pane = env.get("WEZTERM_PANE").map(|v| v.trim().to_string()).filter(|v| !v.is_empty());
    let in_windows_terminal = env.get("WT_SESSION").map(|v| !v.trim().is_empty()).unwrap_or(false);
    let hints: Vec<String> = [
        session.project.clone(),
        session
            .cwd
            .as_deref()
            .and_then(|cwd| cwd.replace('\\', "/").rsplit('/').next().map(str::to_string)),
        session.title.clone(),
    ]
    .into_iter()
    .flatten()
    .filter(|hint| hint.trim().len() >= 2)
    .collect();

    match session.agent {
        AgentSource::Dsh => {
            let target = state.engine.request_navigation(&session_id);
            serde_json::json!({ "status": if target.is_some() { "queued" } else { "not_found" } })
        }
        AgentSource::Codex => {
            // CLI sessions running inside a terminal: prefer activating that terminal.
            if let Some(pane) = &wezterm_pane {
                if platform::focus_wezterm_pane(pane) {
                    return serde_json::json!({ "status": "focused", "via": "wezterm" });
                }
            }
            if in_windows_terminal && platform::focus_terminal_window(&hints) {
                return serde_json::json!({ "status": "focused", "via": "windows-terminal" });
            }
            // Codex Desktop thread deep link. For CLI sessions the OS will simply
            // report that no handler is registered; the UI shows a friendly hint.
            let url = format!("codex://threads/{}", session.id);
            let opened = platform::shell_open(&url);
            if opened {
                return serde_json::json!({ "status": "opened", "url": url });
            }
            if platform::focus_terminal_window(&hints) {
                return serde_json::json!({ "status": "focused", "via": "terminal" });
            }
            serde_json::json!({ "status": "unsupported", "url": url })
        }
        AgentSource::Antigravity => {
            if let Some(pane) = &wezterm_pane {
                if platform::focus_wezterm_pane(pane) {
                    return serde_json::json!({ "status": "focused", "via": "wezterm" });
                }
            }
            if in_windows_terminal && platform::focus_terminal_window(&hints) {
                return serde_json::json!({ "status": "focused", "via": "windows-terminal" });
            }
            let focused = platform::focus_window_contains("Antigravity");
            if focused {
                return serde_json::json!({ "status": "focused", "via": "antigravity" });
            }
            if platform::focus_terminal_window(&hints) {
                return serde_json::json!({ "status": "focused", "via": "terminal" });
            }
            serde_json::json!({ "status": "not_found" })
        }
        AgentSource::Unknown => serde_json::json!({ "status": "unsupported" }),
    }
}

#[tauri::command]
fn get_app_info(state: State<'_, AppState>) -> serde_json::Value {
    let connection: Option<serde_json::Value> = std::fs::read_to_string(paths::connection_file(&state.data_dir))
        .ok()
        .and_then(|raw| serde_json::from_str(&raw).ok());
    serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "protocol": winisland_core::protocol::PROTOCOL_VERSION,
        "data_dir": state.data_dir.to_string_lossy(),
        "log_dir": state.data_dir.join("logs").to_string_lossy(),
        "port": connection.as_ref().and_then(|c| c.get("port")).cloned(),
        "pipe": connection.as_ref().and_then(|c| c.get("pipe")).cloned(),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "helper_path": integrations::resolve_helper_path().to_string_lossy(),
    })
}

#[tauri::command]
fn get_prefs(state: State<'_, AppState>) -> UiPrefs {
    state.prefs.lock().map(|p| p.clone()).unwrap_or_default()
}

#[tauri::command]
fn set_prefs(
    window: tauri::WebviewWindow,
    state: State<'_, AppState>,
    prefs: UiPrefs,
) -> Result<UiPrefs, String> {
    let prefs = prefs.sanitized();
    save_prefs(&state.data_dir, &prefs)?;
    *state.prefs.lock().map_err(|_| "prefs lock poisoned".to_string())? = prefs.clone();
    let expanded = state.expanded.load(Ordering::SeqCst);
    platform::position_island(&window, expanded, prefs.panel_height, prefs.top_offset);
    Ok(prefs)
}

#[tauri::command]
fn open_data_dir(state: State<'_, AppState>) -> bool {
    platform::open_path(&state.data_dir)
}

#[tauri::command]
fn open_external(url: String) -> bool {
    // Only the project's own GitHub pages may be opened through this command.
    if !url.starts_with("https://github.com/Angelyeye/winisland") {
        return false;
    }
    platform::shell_open(&url)
}

/// Public "latest release" page. GitHub answers with a redirect to
/// `/releases/tag/<tag>`; using this route avoids the unauthenticated REST
/// API's shared-IP rate limit (which quickly returns HTTP 403 on busy networks).
const LATEST_RELEASE_URL: &str = "https://github.com/Angelyeye/winisland/releases/latest";

#[derive(Debug, Clone, Serialize)]
struct UpdateInfo {
    current: String,
    latest: String,
    update_available: bool,
    url: String,
    download_url: Option<String>,
    published_at: Option<String>,
    notes: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
struct UpdateProgress {
    downloaded: u64,
    total: Option<u64>,
    percent: Option<f64>,
    done: bool,
}

fn update_installer_url(version: &str) -> Result<String, String> {
    let version = version.trim();
    if version.is_empty()
        || version.len() > 24
        || !version.chars().all(|c| c.is_ascii_digit() || c == '.')
        || version.starts_with('.')
        || version.ends_with('.')
        || version.contains("..")
    {
        return Err("invalid update version".to_string());
    }
    Ok(format!(
        "https://github.com/Angelyeye/winisland/releases/download/v{version}/WinIsland_{version}_x64-setup.exe"
    ))
}

fn parse_version_tuple(text: &str) -> Option<(u64, u64, u64)> {
    let core = text.trim().trim_start_matches(['v', 'V']).split(['-', '+']).next()?;
    let mut parts = core.split('.').map(|part| part.parse::<u64>().ok());
    let major = parts.next()??;
    let minor = parts.next().flatten().unwrap_or(0);
    let patch = parts.next().flatten().unwrap_or(0);
    Some((major, minor, patch))
}

fn version_is_newer(latest: &str, current: &str) -> bool {
    match (parse_version_tuple(latest), parse_version_tuple(current)) {
        (Some(latest), Some(current)) => latest > current,
        _ => false,
    }
}

/// User-initiated update check against the project's public GitHub Releases.
/// No automatic background requests are made; the caller only invokes this
/// when the user clicks "Check for updates".
fn check_for_update_blocking() -> Result<UpdateInfo, String> {
    let tls = native_tls::TlsConnector::builder()
        .build()
        .map_err(|_| "could not initialise TLS".to_string())?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout_connect(Duration::from_secs(5))
        .timeout_read(Duration::from_secs(10))
        .build();
    let response = agent
        .get(LATEST_RELEASE_URL)
        .set("User-Agent", concat!("WinIsland/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|err| match err {
            ureq::Error::Status(code, _) => format!("GitHub API returned HTTP {code}"),
            ureq::Error::Transport(err) => format!("network request failed: {err}"),
        })?;
    // ureq follows the 302 redirect automatically; the final URL carries the tag.
    let final_url = response.get_url().to_string();
    let url = final_url.split(['?', '#']).next().unwrap_or("").to_string();
    let raw_tag = url
        .split("/releases/tag/")
        .nth(1)
        .map(|part| part.trim_end_matches('/').to_string())
        .filter(|tag| !tag.is_empty() && tag != "latest")
        .ok_or_else(|| "could not determine the latest release tag".to_string())?;
    let latest = raw_tag.trim_start_matches(['v', 'V']).to_string();
    if url.is_empty() || !url.starts_with("https://github.com/Angelyeye/winisland/releases/tag/") {
        return Err("unexpected release redirect".to_string());
    }
    let current = env!("CARGO_PKG_VERSION").to_string();
    let update_available = version_is_newer(&latest, &current);
    let download_url = if update_available { update_installer_url(&latest).ok() } else { None };
    Ok(UpdateInfo { current, latest, update_available, url, download_url, published_at: None, notes: None })
}

#[tauri::command]
async fn check_for_update() -> Result<UpdateInfo, String> {
    tokio::task::spawn_blocking(check_for_update_blocking)
        .await
        .map_err(|_| "update check task failed".to_string())?
}

/// Download the official Windows installer for `version` into
/// `<data_dir>/updates/`, streaming progress through `on_progress`.
fn download_installer_file(
    version: &str,
    dest_dir: &std::path::Path,
    mut on_progress: impl FnMut(u64, Option<u64>, bool),
) -> Result<(PathBuf, u64), String> {
    let url = update_installer_url(version)?;
    let tls = native_tls::TlsConnector::builder()
        .build()
        .map_err(|_| "could not initialise TLS".to_string())?;
    let agent = ureq::AgentBuilder::new()
        .tls_connector(std::sync::Arc::new(tls))
        .timeout_connect(Duration::from_secs(8))
        .timeout_read(Duration::from_secs(30))
        .build();
    let response = agent
        .get(&url)
        .set("User-Agent", concat!("WinIsland/", env!("CARGO_PKG_VERSION")))
        .call()
        .map_err(|err| match err {
            ureq::Error::Status(code, _) => format!("download returned HTTP {code}"),
            ureq::Error::Transport(err) => format!("network request failed: {err}"),
        })?;
    let total = response
        .header("Content-Length")
        .and_then(|value| value.trim().parse::<u64>().ok())
        .filter(|value| *value > 0);
    std::fs::create_dir_all(dest_dir).map_err(|_| "could not create updates folder".to_string())?;
    let path = dest_dir.join(format!("WinIsland_{version}_x64-setup.exe"));
    let partial = dest_dir.join(format!("WinIsland_{version}_x64-setup.exe.part"));
    let mut file = std::fs::File::create(&partial).map_err(|_| "could not create update file".to_string())?;
    let mut reader = response.into_reader();
    let mut buffer = vec![0u8; 64 * 1024];
    let mut downloaded: u64 = 0;
    let mut header = Vec::with_capacity(2);
    loop {
        let read = std::io::Read::read(&mut reader, &mut buffer).map_err(|_| "download interrupted".to_string())?;
        if read == 0 {
            break;
        }
        if header.len() < 2 {
            for byte in &buffer[..read] {
                if header.len() >= 2 {
                    break;
                }
                header.push(*byte);
            }
        }
        std::io::Write::write_all(&mut file, &buffer[..read]).map_err(|_| "could not write update file".to_string())?;
        downloaded += read as u64;
        if let Some(limit) = total {
            if downloaded > limit + 1024 {
                let _ = std::fs::remove_file(&partial);
                return Err("download exceeded announced size".to_string());
            }
        } else if downloaded > 128 * 1024 * 1024 {
            let _ = std::fs::remove_file(&partial);
            return Err("update file is unexpectedly large".to_string());
        }
        on_progress(downloaded, total, false);
    }
    let _ = std::io::Write::flush(&mut file);
    drop(file);
    if downloaded < 1_000_000 || header.as_slice() != b"MZ" {
        let _ = std::fs::remove_file(&partial);
        return Err("downloaded file is not a Windows installer".to_string());
    }
    if let Some(limit) = total {
        if downloaded != limit {
            let _ = std::fs::remove_file(&partial);
            return Err("download was incomplete".to_string());
        }
    }
    std::fs::rename(&partial, &path).map_err(|_| "could not finalize update file".to_string())?;
    on_progress(downloaded, total.or(Some(downloaded)), true);
    Ok((path, downloaded))
}

#[tauri::command]
async fn download_update(app: AppHandle, version: String) -> Result<String, String> {
    let Some(state) = app.try_state::<AppState>() else {
        return Err("app state unavailable".to_string());
    };
    let data_dir = state.data_dir.clone();
    let version_for_task = version.clone();
    let app_for_task = app.clone();
    let result = tokio::task::spawn_blocking(move || {
        let dest = data_dir.join("updates");
        let mut last_emit = std::time::Instant::now();
        download_installer_file(&version_for_task, &dest, |downloaded, total, done| {
            // Throttle progress events to ~10 per second (always emit the final one).
            if !done && last_emit.elapsed() < Duration::from_millis(90) {
                return;
            }
            last_emit = std::time::Instant::now();
            let percent = total.map(|total| (downloaded as f64 / total as f64 * 100.0).min(100.0));
            let _ = app_for_task.emit(
                EVENT_UPDATE_PROGRESS,
                UpdateProgress { downloaded, total, percent, done },
            );
        })
    })
    .await
    .map_err(|_| "download task failed".to_string())??;
    Ok(result.0.to_string_lossy().to_string())
}

#[tauri::command]
fn install_update(app: AppHandle, path: String) -> Result<bool, String> {
    let Some(state) = app.try_state::<AppState>() else {
        return Err("app state unavailable".to_string());
    };
    let updates_dir = state.data_dir.join("updates");
    let candidate = PathBuf::from(&path);
    let parent_ok = candidate.parent().map(|parent| parent == updates_dir.as_path()).unwrap_or(false);
    let name_ok = candidate
        .file_name()
        .and_then(|name| name.to_str())
        .map(|name| name.starts_with("WinIsland_") && name.ends_with("_x64-setup.exe"))
        .unwrap_or(false);
    if !parent_ok || !name_ok {
        return Err("refusing to run an update outside the updates folder".to_string());
    }
    let mut header = [0u8; 2];
    use std::io::Read as _;
    std::fs::File::open(&candidate)
        .and_then(|mut file| file.read_exact(&mut header))
        .map_err(|_| "update file is missing or unreadable".to_string())?;
    if &header != b"MZ" {
        return Err("update file is not a Windows executable".to_string());
    }
    std::process::Command::new(&candidate)
        .spawn()
        .map_err(|err| format!("could not start installer: {err}"))?;
    tracing::info!("update installer launched; exiting WinIsland");
    let handle = app.clone();
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        handle.exit(0);
    });
    Ok(true)
}

#[tauri::command]
fn set_startup_enabled(enabled: bool) -> bool {
    platform::set_startup(enabled)
}

#[tauri::command]
fn get_startup_enabled() -> bool {
    platform::get_startup_enabled()
}

#[tauri::command]
fn get_integrations(state: State<'_, AppState>) -> Vec<integrations::IntegrationStatus> {
    integrations::all(&state.data_dir)
}

#[tauri::command]
fn install_integration(state: State<'_, AppState>, agent: String) -> integrations::IntegrationActionResult {
    let result = integrations::install(&agent, &state.data_dir);
    tracing::info!(agent = %agent, ok = result.ok, changed = result.changed, message = %result.message, "install_integration");
    result
}

#[tauri::command]
fn uninstall_integration(state: State<'_, AppState>, agent: String) -> integrations::IntegrationActionResult {
    let result = integrations::uninstall(&agent, &state.data_dir);
    tracing::info!(agent = %agent, ok = result.ok, changed = result.changed, message = %result.message, "uninstall_integration");
    result
}

// ---------------------------------------------------------------------------
// Tray + backend-driven expand/collapse
// ---------------------------------------------------------------------------

fn toggle_from_backend(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else { return };
    if state.auto_hidden.load(Ordering::SeqCst) {
        return;
    }
    let Some(window) = app.get_webview_window("island") else { return };
    let now_expanded = !state.expanded.load(Ordering::SeqCst);
    let prefs = load_prefs(&state.data_dir);
    platform::position_island(&window, now_expanded, prefs.panel_height, prefs.top_offset);
    state.expanded.store(now_expanded, Ordering::SeqCst);
    let _ = window.emit(EVENT_EXPANDED, now_expanded);
}

/// Expand the island if needed and open the quick session switcher palette.
fn open_switcher_from_backend(app: &AppHandle) {
    let Some(state) = app.try_state::<AppState>() else { return };
    if state.auto_hidden.load(Ordering::SeqCst) {
        return;
    }
    let Some(window) = app.get_webview_window("island") else { return };
    if !state.expanded.load(Ordering::SeqCst) {
        let prefs = load_prefs(&state.data_dir);
        platform::position_island(&window, true, prefs.panel_height, prefs.top_offset);
        state.expanded.store(true, Ordering::SeqCst);
        let _ = window.emit(EVENT_EXPANDED, true);
    }
    let _ = window.emit(EVENT_SWITCHER, true);
}

fn setup_tray(app: &AppHandle) -> tauri::Result<()> {
    use tauri::menu::{Menu, MenuItem, PredefinedMenuItem};
    use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

    let toggle_item = MenuItem::with_id(app, "toggle", "展开 / 收起面板", true, None::<&str>)?;
    let data_item = MenuItem::with_id(app, "data", "打开数据目录", true, None::<&str>)?;
    let separator = PredefinedMenuItem::separator(app)?;
    let quit_item = MenuItem::with_id(app, "quit", "退出 WinIsland", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&toggle_item, &data_item, &separator, &quit_item])?;
    let icon = tauri::image::Image::from_bytes(include_bytes!("../icons/tray.png"))?;

    TrayIconBuilder::with_id("winisland-tray")
        .icon(icon)
        .tooltip("WinIsland")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| match event.id().as_ref() {
            "quit" => app.exit(0),
            "data" => {
                if let Some(state) = app.try_state::<AppState>() {
                    platform::open_path(&state.data_dir);
                }
            }
            "toggle" => toggle_from_backend(app),
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_from_backend(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

fn session_display_title(session: &winisland_core::Session) -> String {
    session
        .title
        .clone()
        .filter(|value| !value.trim().is_empty())
        .or_else(|| session.project.clone())
        .unwrap_or_else(|| "WinIsland".to_string())
}

fn clip_text(text: &str, max_chars: usize) -> String {
    let line = text
        .lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .trim_start_matches(['#', '>', '-', '*', ' ']);
    let mut out: String = line.chars().take(max_chars).collect();
    if line.chars().count() > max_chars {
        out.push('…');
    }
    out
}

/// Is `minute` (local minutes since midnight) inside the configured quiet
/// window? Windows that wrap past midnight (22:00 → 07:00) are supported;
/// start == end is treated as "no window" to avoid accidental all-day silence.
pub(crate) fn quiet_hours_now(prefs: &UiPrefs, minute: u32) -> bool {
    if !prefs.quiet_hours_enabled {
        return false;
    }
    let start = prefs.quiet_start_minute % 1440;
    let end = prefs.quiet_end_minute % 1440;
    let minute = minute % 1440;
    if start == end {
        return false;
    }
    if start < end {
        minute >= start && minute < end
    } else {
        minute >= start || minute < end
    }
}

fn session_matches_silent_rules(session: &winisland_core::Session, rules: &[String]) -> bool {
    if rules.is_empty() {
        return false;
    }
    let mut haystack = String::new();
    for part in [
        session.title.as_deref(),
        session.project.as_deref(),
        session.last_prompt.as_deref(),
        session.last_tool_name.as_deref(),
        session.current_step.as_deref(),
        session.last_error.as_deref(),
    ]
    .into_iter()
    .flatten()
    {
        haystack.push_str(part);
        haystack.push('\n');
    }
    let lower = haystack.to_lowercase();
    rules.iter().any(|rule| {
        let keyword = rule.trim().to_lowercase();
        !keyword.is_empty() && lower.contains(&keyword)
    })
}

/// Translate engine snapshot changes into Windows toast notifications.
fn spawn_notification_task(app: AppHandle, engine: Arc<Engine>) {
    use tauri_plugin_notification::NotificationExt;
    tauri::async_runtime::spawn(async move {
        let mut rx = engine.subscribe();
        let mut previous: Option<AppSnapshot> = Some(engine.snapshot());
        loop {
            let snapshot = match rx.recv().await {
                Ok(snapshot) => snapshot,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => engine.snapshot(),
                Err(_) => break,
            };
            let Some(prev) = previous.replace(snapshot.clone()) else { continue };
            let Some(state) = app.try_state::<AppState>() else { continue };
            let prefs = load_prefs(&state.data_dir);
            if !prefs.notifications
                || state.auto_hidden.load(Ordering::SeqCst)
                || quiet_hours_now(&prefs, platform::local_minutes_now())
            {
                continue;
            }
            let english = prefs.language == "en";
            let silent_rules = prefs.silent_rules.clone();
            let prev_pending: HashSet<String> =
                prev.sessions.iter().flat_map(|s| s.pending.iter().map(|p| p.id.clone())).collect();
            let mut toasts: Vec<(String, String)> = Vec::new();
            for session in &snapshot.sessions {
                if session_matches_silent_rules(session, &silent_rules) {
                    continue;
                }
                let name = session_display_title(session);
                for pending in &session.pending {
                    if prev_pending.contains(&pending.id) {
                        continue;
                    }
                    let (title, detail) = match pending.kind {
                        PendingKind::Approval => (
                            if english { format!("Approval needed · {name}") } else { format!("需要批准 · {name}") },
                            pending
                                .approval
                                .as_ref()
                                .and_then(|a| a.title.clone())
                                .or_else(|| pending.tool.as_ref().map(|t| t.name.clone()))
                                .unwrap_or_default(),
                        ),
                        PendingKind::Question => (
                            if english { format!("Answer needed · {name}") } else { format!("需要回答 · {name}") },
                            pending
                                .question
                                .as_ref()
                                .and_then(|q| q.questions.first())
                                .map(|q| q.question.clone())
                                .unwrap_or_default(),
                        ),
                        PendingKind::Plan => (
                            if english { format!("Plan review · {name}") } else { format!("计划待审阅 · {name}") },
                            pending.plan.as_ref().and_then(|p| p.title.clone()).unwrap_or_default(),
                        ),
                    };
                    toasts.push((title, clip_text(&detail, 170)));
                }
            }
            for session in &snapshot.sessions {
                if session_matches_silent_rules(session, &silent_rules) {
                    continue;
                }
                let Some(before) = prev.sessions.iter().find(|s| s.id == session.id) else { continue };
                if before.status == session.status {
                    continue;
                }
                let name = session_display_title(session);
                match session.status {
                    SessionStatus::Done => {
                        if prefs.glance {
                            continue;
                        }
                        let title =
                            if english { format!("Task complete · {name}") } else { format!("任务完成 · {name}") };
                        let body = clip_text(session.last_result.as_deref().unwrap_or(""), 170);
                        toasts.push((title, body));
                    }
                    SessionStatus::Error => {
                        let title = if english { format!("Agent error · {name}") } else { format!("Agent 出错 · {name}") };
                        let body = clip_text(session.last_error.as_deref().unwrap_or(""), 170);
                        toasts.push((title, body));
                    }
                    _ => {}
                }
            }
            for (title, body) in toasts {
                let mut builder = app.notification().builder().title(title);
                if !body.is_empty() {
                    builder = builder.body(body);
                }
                match builder.show() {
                    Ok(()) => tracing::info!("system notification shown"),
                    Err(err) => tracing::warn!(error = %err, "system notification failed"),
                }
            }
        }
    });
}

/// Hide the island while another process is full-screen; restore afterwards.
fn spawn_fullscreen_watcher(app: AppHandle) {
    tauri::async_runtime::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_millis(1500));
        interval.tick().await;
        let mut last_quiet: Option<bool> = None;
        loop {
            interval.tick().await;
            let Some(state) = app.try_state::<AppState>() else { continue };
            let Some(window) = app.get_webview_window("island") else { continue };
            let fullscreen = platform::is_fullscreen_foreground(std::process::id());
            let hidden = state.auto_hidden.load(Ordering::SeqCst);
            let prefs = load_prefs(&state.data_dir);
            if fullscreen && !hidden {
                let _ = window.hide();
                state.auto_hidden.store(true, Ordering::SeqCst);
                tracing::info!("fullscreen foreground detected — island hidden");
            } else if !fullscreen && hidden {
                platform::apply_island_styles(&window, true);
                platform::position_island(
                    &window,
                    state.expanded.load(Ordering::SeqCst),
                    prefs.panel_height,
                    prefs.top_offset,
                );
                let _ = window.show();
                platform::apply_island_styles(&window, true);
                state.auto_hidden.store(false, Ordering::SeqCst);
                tracing::info!("fullscreen foreground ended — island restored");
            }
            let quiet = fullscreen || quiet_hours_now(&prefs, platform::local_minutes_now());
            if last_quiet != Some(quiet) {
                last_quiet = Some(quiet);
                let _ = app.emit(EVENT_QUIET, quiet);
                tracing::info!(quiet, "quiet state changed");
            }
        }
    });
}

// ---------------------------------------------------------------------------
// Entry point
// ---------------------------------------------------------------------------

fn main() {
    let data_dir = paths::data_dir();
    let _ = std::fs::create_dir_all(data_dir.join("logs"));
    let file_appender = tracing_appender::rolling::daily(data_dir.join("logs"), "winisland.log");
    let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
    let filter = tracing_subscriber::EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| "info,winisland=debug,winisland_core=info".into());
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_ansi(false)
        .with_writer(non_blocking)
        .try_init();
    tracing::info!(version = env!("CARGO_PKG_VERSION"), dir = %data_dir.display(), "WinIsland starting");

    let engine = match Engine::open(&data_dir) {
        Ok(engine) => Arc::new(engine),
        Err(err) => {
            tracing::error!(error = %err, "failed to open WinIsland state database");
            // Surface a visible failure instead of silently exiting.
            platform::shell_open(&format!("notepad.exe \"{}\"", data_dir.join("logs").display()));
            return;
        }
    };
    let prefs = load_prefs(&data_dir);

    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_notification::init())
        .plugin({
            let toggle = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyI);
            let switcher = Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyO);
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(move |app, shortcut, event| {
                    if event.state() == ShortcutState::Pressed {
                        if shortcut == &toggle {
                            toggle_from_backend(app);
                        } else if shortcut == &switcher {
                            open_switcher_from_backend(app);
                        }
                    }
                })
                .build()
        })
        .plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            // A second launch simply reveals the existing island.
            if let Some(state) = app.try_state::<AppState>() {
                if !state.expanded.load(Ordering::SeqCst) {
                    toggle_from_backend(app);
                }
            }
        }))
        .manage(AppState {
            engine: engine.clone(),
            data_dir: data_dir.clone(),
            expanded: AtomicBool::new(false),
            input_active: AtomicBool::new(false),
            auto_hidden: AtomicBool::new(false),
            prefs: std::sync::Mutex::new(prefs.clone()),
            server: std::sync::Mutex::new(None),
            _log_guard: guard,
        })
        .invoke_handler(tauri::generate_handler![
            get_snapshot,
            decide,
            mark_read,
            archive_session,
            dismiss_session,
            set_island_expanded,
            set_input_mode,
            jump_to_session,
            get_app_info,
            get_prefs,
            set_prefs,
            open_data_dir,
            open_external,
            check_for_update,
            download_update,
            install_update,
            set_startup_enabled,
            get_startup_enabled,
            get_archived_sessions,
            get_integrations,
            install_integration,
            uninstall_integration
        ])
        .setup({
            let engine = engine.clone();
            let data_dir = data_dir.clone();
            move |app| {
                let handle = app.handle().clone();

                // 1. Local services: loopback HTTP + named pipe.
                let engine_for_server = engine.clone();
                let dir_for_server = data_dir.clone();
                let server = tauri::async_runtime::block_on(async move {
                    LocalServer::start(engine_for_server, &dir_for_server).await
                })
                .map_err(|e| format!("failed to start local services: {e}"))?;
                tracing::info!(
                    port = server.connection.port,
                    pipe = %server.connection.pipe,
                    "local services started"
                );
                if let Some(state) = app.try_state::<AppState>() {
                    if let Ok(mut guard) = state.server.lock() {
                        *guard = Some(server);
                    }
                }

                // 2. Snapshot fan-out to the web UI.
                let engine_events = engine.clone();
                let handle_events = handle.clone();
                tauri::async_runtime::spawn(async move {
                    let mut rx = engine_events.subscribe();
                    loop {
                        match rx.recv().await {
                            Ok(snapshot) => {
                                let _ = handle_events.emit(EVENT_SNAPSHOT, &snapshot);
                            }
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                                let _ = handle_events.emit(EVENT_SNAPSHOT, &engine_events.snapshot());
                            }
                            Err(_) => break,
                        }
                    }
                });

                // 3. Time-driven state transitions (pending expiry, stall fallback, cleanup).
                let engine_tick = engine.clone();
                tauri::async_runtime::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(20));
                    interval.tick().await;
                    loop {
                        interval.tick().await;
                        let effects = engine_tick.tick();
                        for effect in effects {
                            tracing::debug!(?effect, "engine tick effect");
                        }
                    }
                });

                // 3b. Local usage sources (read-only): Codex rollout rate limits
                // and the DeepSeek Harness cost-tracker ledger. Fires on start
                // and every 25 s; only changed values are fed to the alert
                // state machine so a static source never inflates "updated Xs ago".
                let engine_usage = engine.clone();
                tauri::async_runtime::spawn(async move {
                    let codex_home = winisland_core::adapters::codex_hooks::default_codex_home();
                    let dsh_home = winisland_core::adapters::dsh_cost::default_dsh_home();
                    let mut interval = tokio::time::interval(Duration::from_secs(25));
                    let mut last_codex_key: Option<String> = None;
                    let mut last_dsh_key: Option<String> = None;
                    loop {
                        interval.tick().await;
                        let now = winisland_core::protocol::now_ms();
                        if let Some(snapshot) =
                            winisland_core::adapters::rollout::latest_codex_usage(&codex_home, now)
                        {
                            let key =
                                serde_json::to_string(&(&snapshot.windows, &snapshot.plan)).unwrap_or_default();
                            if last_codex_key.as_deref() != Some(key.as_str()) {
                                last_codex_key = Some(key);
                                let alerts = engine_usage.usage_observe(snapshot);
                                for alert in alerts {
                                    tracing::info!(?alert, "usage alert raised");
                                }
                            }
                        }
                        if let Some(snapshot) =
                            winisland_core::adapters::dsh_cost::latest_dsh_usage(&dsh_home, now)
                        {
                            let key = serde_json::to_string(
                                &snapshot.windows.iter().map(|w| w.detail.clone()).collect::<Vec<_>>(),
                            )
                            .unwrap_or_default();
                            if last_dsh_key.as_deref() != Some(key.as_str()) {
                                last_dsh_key = Some(key);
                                let alerts = engine_usage.usage_observe(snapshot);
                                for alert in alerts {
                                    tracing::info!(?alert, "usage alert raised");
                                }
                            }
                        }
                    }
                });

                // 3c. Antigravity quota via the official CLI (`agy.exe usage --json`).
                // The CLI call blocks for a few seconds, so it runs on a blocking
                // thread every 60 s and never holds up the async runtime. Missing
                // or older CLIs simply yield no snapshot; the next tick retries.
                let engine_antigravity = engine.clone();
                tauri::async_runtime::spawn(async move {
                    let home = winisland_core::adapters::antigravity_usage::default_antigravity_home();
                    let mut interval = tokio::time::interval(Duration::from_secs(60));
                    let mut last_key: Option<String> = None;
                    loop {
                        interval.tick().await;
                        let now = winisland_core::protocol::now_ms();
                        let home_for_call = home.clone();
                        let snapshot = tokio::task::spawn_blocking(move || {
                            winisland_core::adapters::antigravity_usage::latest_antigravity_usage(&home_for_call, now)
                        })
                        .await
                        .ok()
                        .flatten();
                        let Some(snapshot) = snapshot else {
                            // CLI missing / signed out / timed out: retry well before
                            // the next regular tick so a slow probe does not hide the
                            // quota for a full minute.
                            tracing::debug!("antigravity usage unavailable; retrying in 8s");
                            tokio::time::sleep(Duration::from_secs(8)).await;
                            continue;
                        };
                        let key = serde_json::to_string(
                            &snapshot
                                .windows
                                .iter()
                                .map(|w| (&w.label, w.used_percent, w.resets_at, &w.detail))
                                .collect::<Vec<_>>(),
                        )
                        .unwrap_or_default();
                        if last_key.as_deref() != Some(key.as_str()) {
                            last_key = Some(key);
                            let alerts = engine_antigravity.usage_observe(snapshot);
                            for alert in alerts {
                                tracing::info!(?alert, "usage alert raised");
                            }
                        }
                    }
                });

                // 4. The island window.
                let prefs_now = load_prefs(&data_dir);
                tracing::info!("creating island window");
                let island = tauri::WebviewWindowBuilder::new(
                    app,
                    "island",
                    tauri::WebviewUrl::App("index.html".into()),
                )
                .title("WinIsland")
                .inner_size(392.0, 44.0)
                .decorations(false)
                .transparent(true)
                .always_on_top(true)
                .skip_taskbar(true)
                .resizable(false)
                .maximizable(false)
                .minimizable(false)
                .closable(false)
                .shadow(false)
                .focused(false)
                .visible(false)
                .data_directory(data_dir.join("webview"))
                .build()
                .map_err(|err| {
                    tracing::error!(error = %err, "island window creation failed");
                    err
                })?;
                tracing::info!("island window created");
                platform::apply_island_styles(&island, true);
                platform::position_island(&island, false, prefs_now.panel_height, prefs_now.top_offset);
                tracing::info!("island positioned");
                if let Err(err) = island.show() {
                    tracing::error!(error = %err, "island show failed");
                    return Err(err.into());
                }
                platform::apply_island_styles(&island, true);
                tracing::info!("island shown");

                // 5. Tray icon.
                if let Err(err) = setup_tray(app.handle()) {
                    tracing::warn!(error = %err, "failed to create tray icon");
                }
                {
                    use tauri_plugin_global_shortcut::GlobalShortcutExt;
                    for shortcut in [
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyI),
                        Shortcut::new(Some(Modifiers::CONTROL | Modifiers::ALT), Code::KeyO),
                    ] {
                        if let Err(err) = app.global_shortcut().register(shortcut) {
                            tracing::warn!(error = %err, %shortcut, "failed to register global shortcut");
                        } else {
                            tracing::info!(%shortcut, "global shortcut registered");
                        }
                    }
                }
                spawn_notification_task(handle.clone(), engine.clone());
                spawn_fullscreen_watcher(handle.clone());
                let _ = handle; // keep the handle alive for the closures above
                Ok(())
            }
        });

    let app = builder
        .build(tauri::generate_context!())
        .expect("error while building WinIsland");
    app.run(move |app_handle, event| {
        if let RunEvent::Exit = event {
            if let Some(state) = app_handle.try_state::<AppState>() {
                let _ = std::fs::remove_file(paths::connection_file(&state.data_dir));
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use winisland_core::protocol::{AgentSource, Event, EventKind};

    #[test]
    fn ui_prefs_defaults_and_sanitising() {
        // Older prefs.json files without notification / silent-rule fields keep sane defaults.
        let old: UiPrefs = serde_json::from_str(r#"{"top_offset":10,"panel_height":700}"#).unwrap();
        assert_eq!(old.top_offset, 10);
        assert!(old.notifications);
        assert_eq!(old.language, "zh");
        assert!(old.silent_rules.is_empty());

        let messy = UiPrefs {
            top_offset: 200,
            panel_height: 10,
            notifications: false,
            language: "fr".into(),
            silent_rules: vec![
                " billing ".into(),
                "BILLING".into(),
                "  ".into(),
                "x".repeat(300),
            ],
            ..UiPrefs::default()
        };
        let clean = messy.sanitized();
        assert_eq!(clean.top_offset, 48);
        assert_eq!(clean.panel_height, 420);
        assert!(!clean.notifications);
        assert_eq!(clean.language, "zh");
        assert_eq!(clean.silent_rules.len(), 2);
        assert_eq!(clean.silent_rules[0], "billing");
        assert_eq!(clean.silent_rules[1].chars().count(), 80);
    }

    #[test]
    fn quiet_hours_cover_wrapping_daytime_and_disabled_cases() {
        let mut prefs = UiPrefs::default();
        assert!(!prefs.quiet_hours_enabled);
        assert!(!quiet_hours_now(&prefs, 23 * 60));
        // Default window 22:00 → 07:00 wraps midnight.
        prefs.quiet_hours_enabled = true;
        assert!(!quiet_hours_now(&prefs, 21 * 60 + 59));
        assert!(quiet_hours_now(&prefs, 22 * 60));
        assert!(quiet_hours_now(&prefs, 23 * 60 + 30));
        assert!(quiet_hours_now(&prefs, 0));
        assert!(quiet_hours_now(&prefs, 6 * 60 + 59));
        assert!(!quiet_hours_now(&prefs, 7 * 60));
        assert!(!quiet_hours_now(&prefs, 12 * 60));
        // Daytime window 09:00 → 17:00.
        prefs.quiet_start_minute = 9 * 60;
        prefs.quiet_end_minute = 17 * 60;
        assert!(quiet_hours_now(&prefs, 9 * 60));
        assert!(quiet_hours_now(&prefs, 16 * 60 + 59));
        assert!(!quiet_hours_now(&prefs, 17 * 60));
        assert!(!quiet_hours_now(&prefs, 8 * 60 + 59));
        // Equal endpoints are not an all-day silence.
        prefs.quiet_start_minute = 600;
        prefs.quiet_end_minute = 600;
        assert!(!quiet_hours_now(&prefs, 600));
        // Out-of-range minutes are normalised by sanitized().
        let clean = UiPrefs { quiet_start_minute: 2000, quiet_end_minute: u32::MAX, ..UiPrefs::default() }.sanitized();
        assert_eq!(clean.quiet_start_minute, 2000 % 1440);
        assert_eq!(clean.quiet_end_minute, u32::MAX % 1440);
    }

    #[test]
    fn update_version_comparison_and_parsing() {
        assert_eq!(parse_version_tuple("v0.5.0"), Some((0, 5, 0)));
        assert_eq!(parse_version_tuple("0.4.10"), Some((0, 4, 10)));
        assert_eq!(parse_version_tuple("1.0"), Some((1, 0, 0)));
        assert_eq!(parse_version_tuple("v0.6.0-rc.1"), Some((0, 6, 0)));
        assert_eq!(parse_version_tuple("not-a-version"), None);
        assert!(version_is_newer("v0.5.0", "0.4.1"));
        assert!(version_is_newer("0.4.10", "0.4.9"));
        assert!(version_is_newer("1.0", "0.9.9"));
        assert!(!version_is_newer("0.4.1", "0.4.1"));
        assert!(!version_is_newer("0.4.0", "0.4.1"));
        assert!(!version_is_newer("garbage", "0.4.1"));
    }

    #[test]
    #[ignore = "network: contacts the public GitHub Releases API"]
    fn live_update_check_reads_latest_release() {
        let info = check_for_update_blocking().expect("GitHub Releases API should be reachable");
        assert!(!info.current.is_empty());
        assert!(!info.latest.is_empty());
        assert!(info.url.starts_with("https://github.com/Angelyeye/winisland/"));
        println!(
            "live update check: current={} latest={} available={}",
            info.current, info.latest, info.update_available
        );
    }

    #[test]
    fn update_installer_url_validates_versions() {
        assert_eq!(
            update_installer_url("0.7.0").unwrap(),
            "https://github.com/Angelyeye/winisland/releases/download/v0.7.0/WinIsland_0.7.0_x64-setup.exe"
        );
        for bad in ["", "latest", "1.2.3/../evil", "v1.2.3", "1.2.3?x=1", "1..2", ".5", "5."] {
            assert!(update_installer_url(bad).is_err(), "expected rejection for {bad:?}");
        }
        assert!(update_installer_url(&"9".repeat(30)).is_err());
    }

    #[test]
    #[ignore = "network: downloads the real release installer from GitHub"]
    fn live_download_installer_verifies_pe_header() {
        let info = check_for_update_blocking().expect("GitHub Releases latest page should be reachable");
        let dir = std::env::temp_dir().join(format!("winisland-update-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (path, size) =
            download_installer_file(&info.latest, &dir, |_, _, _| {}).expect("installer download should succeed");
        assert!(size > 1_000_000, "installer is unexpectedly small: {size}");
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], b"MZ");
        println!("downloaded installer v{}: {} bytes to {}", info.latest, size, path.display());
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_dir(&dir);
    }

    #[test]
    fn silent_rules_match_title_prompt_and_tool_names() {
        let engine = Engine::in_memory().unwrap();
        let mut prompt = Event::new(AgentSource::Codex, EventKind::Prompt, "s1");
        prompt.text = Some("Refactor the Billing reconciliation".into());
        prompt.title = Some("Refactor billing".into());
        engine.ingest(prompt).unwrap();
        let mut tool = Event::new(AgentSource::Codex, EventKind::ToolStart, "s1");
        tool.tool = Some(winisland_core::ToolInfo {
            name: "apply_patch".into(),
            input: Some(serde_json::json!({"command": "cargo test"})),
            summary: Some("cargo test".into()),
        });
        engine.ingest(tool).unwrap();
        let snapshot = engine.snapshot();
        let session = &snapshot.sessions[0];
        assert!(session_matches_silent_rules(session, &["billing".to_string()]));
        assert!(session_matches_silent_rules(session, &["REFACTOR".to_string()]));
        assert!(session_matches_silent_rules(session, &["apply_patch".to_string()]));
        assert!(!session_matches_silent_rules(session, &["kubernetes".to_string()]));
        assert!(!session_matches_silent_rules(session, &[]));
        // Blank keywords never silence everything.
        assert!(!session_matches_silent_rules(session, &["   ".to_string()]));
    }
}
