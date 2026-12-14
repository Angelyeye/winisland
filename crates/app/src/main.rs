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
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::{AppHandle, Emitter, Manager, RunEvent, State};
use winisland_core::engine::{AppSnapshot, Engine};
use winisland_core::protocol::Decision;
use winisland_core::server::LocalServer;
use winisland_core::state::DecideOutcome;
use winisland_core::AgentSource;
use winisland_core::paths;

const EVENT_SNAPSHOT: &str = "winisland://snapshot";
const EVENT_EXPANDED: &str = "winisland://expanded";

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct UiPrefs {
    /// Logical pixels between the screen's top edge and the island.
    top_offset: i32,
    /// Height of the expanded panel in logical pixels.
    panel_height: u32,
}

impl Default for UiPrefs {
    fn default() -> Self {
        Self { top_offset: 0, panel_height: 640 }
    }
}

impl UiPrefs {
    fn sanitized(mut self) -> Self {
        self.top_offset = self.top_offset.clamp(0, 48);
        self.panel_height = self.panel_height.clamp(420, 900);
        self
    }
}

struct AppState {
    engine: Arc<Engine>,
    data_dir: PathBuf,
    expanded: AtomicBool,
    input_active: AtomicBool,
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
    match session.agent {
        AgentSource::Dsh => {
            let target = state.engine.request_navigation(&session_id);
            serde_json::json!({ "status": if target.is_some() { "queued" } else { "not_found" } })
        }
        AgentSource::Codex => {
            // Codex Desktop thread deep link. For CLI sessions the OS will simply
            // report that no handler is registered; the UI shows a friendly hint.
            let url = format!("codex://threads/{}", session.id);
            let opened = platform::shell_open(&url);
            serde_json::json!({ "status": if opened { "opened" } else { "unsupported" }, "url": url })
        }
        AgentSource::Antigravity => {
            let focused = platform::focus_window_contains("Antigravity");
            serde_json::json!({ "status": if focused { "focused" } else { "not_found" } })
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
    let Some(window) = app.get_webview_window("island") else { return };
    let now_expanded = !state.expanded.load(Ordering::SeqCst);
    let prefs = load_prefs(&state.data_dir);
    platform::position_island(&window, now_expanded, prefs.panel_height, prefs.top_offset);
    state.expanded.store(now_expanded, Ordering::SeqCst);
    let _ = window.emit(EVENT_EXPANDED, now_expanded);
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
            set_startup_enabled,
            get_startup_enabled,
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

                // 3b. Codex usage from local rollout transcripts (read-only).
                // Fires on start and then every 25 s; only new values are fed to
                // the alert state machine so a static rollout never inflates
                // "updated Xs ago".
                let engine_usage = engine.clone();
                tauri::async_runtime::spawn(async move {
                    let codex_home = winisland_core::adapters::codex_hooks::default_codex_home();
                    let mut interval = tokio::time::interval(Duration::from_secs(25));
                    let mut last_key: Option<String> = None;
                    loop {
                        interval.tick().await;
                        let now = winisland_core::protocol::now_ms();
                        let Some(snapshot) =
                            winisland_core::adapters::rollout::latest_codex_usage(&codex_home, now)
                        else {
                            continue;
                        };
                        let key = serde_json::to_string(&(&snapshot.windows, &snapshot.plan)).unwrap_or_default();
                        if last_key.as_deref() != Some(key.as_str()) {
                            last_key = Some(key);
                            let alerts = engine_usage.usage_observe(snapshot);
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
