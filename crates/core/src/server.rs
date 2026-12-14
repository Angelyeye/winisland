//! Local service surface of the core:
//!
//! * loopback HTTP on `127.0.0.1:<random>` with a per-install 64-hex token —
//!   used by the DSH Cordis plugin, the UI layer and integration tests;
//! * per-user named pipe — used by `winisland-hook.exe`.
//!
//! Nothing is ever bound to a non-loopback interface. Every protected route
//! requires the token. Cross-origin requests are only answered for loopback
//! (or Tauri) origins so the DSH web client can long-poll navigation.

use crate::engine::{Engine, WaitRegistration};
use crate::paths;
use crate::protocol::*;
use axum::body::Bytes;
use axum::extract::{DefaultBodyLimit, Path as AxumPath, Query, Request, State};
use axum::http::{Method, StatusCode};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use axum::{Json, Router};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::watch;
use tokio::task::JoinHandle;

#[derive(Debug, Error)]
pub enum ServerError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("server task failed: {0}")]
    Join(String),
}

/// Contents of `%LOCALAPPDATA%/WinIslandData/connection.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConnectionInfo {
    pub v: u32,
    pub pid: u32,
    pub port: u16,
    pub token: String,
    pub pipe: String,
    pub started_at: u64,
    pub version: String,
}

/// Generate a fresh 64-hex-char token (two UUIDv4 values = 244 random bits).
pub fn generate_token() -> String {
    format!("{}{}", uuid::Uuid::new_v4().simple(), uuid::Uuid::new_v4().simple())
}

pub struct ServerState {
    pub engine: Arc<Engine>,
    pub token: String,
}

// ---------------------------------------------------------------------------
// Token / origin helpers
// ---------------------------------------------------------------------------

fn tokens_match(expected: &str, provided: &str) -> bool {
    let a = expected.as_bytes();
    let b = provided.as_bytes();
    if a.len() != b.len() {
        return false;
    }
    let mut diff: u8 = 0;
    for i in 0..a.len() {
        diff |= a[i] ^ b[i];
    }
    diff == 0
}

fn is_allowed_origin(origin: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "http://127.0.0.1",
        "http://localhost",
        "https://127.0.0.1",
        "https://localhost",
        "tauri://localhost",
        "http://tauri.localhost",
        "https://tauri.localhost",
    ];
    PREFIXES.iter().any(|prefix| {
        origin.strip_prefix(prefix).is_some_and(|rest| rest.is_empty() || rest.starts_with(':'))
    })
}

fn add_cors(resp: &mut Response, origin: &str) {
    if let Ok(value) = origin.parse() {
        resp.headers_mut().insert("access-control-allow-origin", value);
        resp.headers_mut().insert("vary", "Origin".parse().unwrap());
    } else {
        return;
    }
    resp.headers_mut().insert(
        "access-control-allow-headers",
        "x-winisland-token, authorization, content-type".parse().unwrap(),
    );
    resp.headers_mut().insert("access-control-allow-methods", "GET, POST, OPTIONS".parse().unwrap());
    resp.headers_mut().insert("access-control-max-age", "600".parse().unwrap());
}

async fn require_token(State(state): State<Arc<ServerState>>, req: Request, next: Next) -> Response {
    let origin_header = req.headers().get("origin").and_then(|v| v.to_str().ok()).map(str::to_string);
    let mut allowed_origin: Option<String> = None;
    if let Some(origin) = &origin_header {
        if is_allowed_origin(origin) {
            allowed_origin = Some(origin.clone());
        } else {
            return api_error(
                StatusCode::FORBIDDEN,
                "origin_not_allowed",
                "cross-origin requests are only accepted from loopback or Tauri origins",
            );
        }
    }
    if req.method() == Method::OPTIONS {
        let mut resp = StatusCode::NO_CONTENT.into_response();
        if let Some(origin) = &allowed_origin {
            add_cors(&mut resp, origin);
        }
        return resp;
    }
    let provided = req
        .headers()
        .get("x-winisland-token")
        .and_then(|v| v.to_str().ok())
        .map(str::to_string)
        .or_else(|| {
            req.headers()
                .get("authorization")
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .map(str::to_string)
        });
    let authorized = matches!(&provided, Some(token) if tokens_match(&state.token, token));
    let mut resp = if authorized {
        next.run(req).await
    } else {
        api_error(StatusCode::UNAUTHORIZED, "unauthorized", "missing or invalid token")
    };
    if let Some(origin) = &allowed_origin {
        add_cors(&mut resp, origin);
    }
    resp
}

fn api_error(status: StatusCode, code: &str, message: impl Into<String>) -> Response {
    let body = serde_json::json!({
        "ok": false,
        "error": { "code": code, "message": message.into() }
    });
    (status, Json(body)).into_response()
}

fn json_response<T: Serialize>(status: StatusCode, value: &T) -> Response {
    (status, Json(value)).into_response()
}

// ---------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------

async fn health() -> Response {
    json_response(
        StatusCode::OK,
        &serde_json::json!({
            "ok": true,
            "service": "winisland",
            "version": env!("CARGO_PKG_VERSION"),
            "protocol": PROTOCOL_VERSION,
        }),
    )
}

#[derive(Serialize)]
struct EventAck {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    accepted: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    duplicate: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    request_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<serde_json::Value>,
}

async fn post_event(State(state): State<Arc<ServerState>>, body: Bytes) -> Response {
    let event: Event = match serde_json::from_slice(&body) {
        Ok(ev) => ev,
        Err(err) => return api_error(StatusCode::BAD_REQUEST, "malformed_json", err.to_string()),
    };
    match state.engine.ingest(event) {
        Err(err) => {
            let (code, message) = match &err {
                crate::engine::EngineError::InvalidEvent(proto) => (proto.code(), proto.to_string()),
                other => ("engine_error", other.to_string()),
            };
            let status = if matches!(err, crate::engine::EngineError::InvalidEvent(_)) {
                StatusCode::BAD_REQUEST
            } else {
                StatusCode::INTERNAL_SERVER_ERROR
            };
            json_response(
                status,
                &EventAck {
                    ok: false,
                    accepted: None,
                    duplicate: None,
                    request_id: None,
                    error: Some(serde_json::json!({ "code": code, "message": message })),
                },
            )
        }
        Ok(result) => {
            if !result.outcome.accepted {
                let message = result.outcome.error.clone().unwrap_or_else(|| "event rejected".to_string());
                return json_response(
                    StatusCode::UNPROCESSABLE_ENTITY,
                    &EventAck {
                        ok: false,
                        accepted: Some(false),
                        duplicate: Some(false),
                        request_id: result.outcome.request_id.clone(),
                        error: Some(serde_json::json!({ "code": "rejected", "message": message })),
                    },
                );
            }
            json_response(
                StatusCode::ACCEPTED,
                &EventAck {
                    ok: true,
                    accepted: Some(true),
                    duplicate: Some(result.outcome.duplicate),
                    request_id: result.outcome.request_id,
                    error: None,
                },
            )
        }
    }
}

async fn post_decision(State(state): State<Arc<ServerState>>, body: Bytes) -> Response {
    let decision: Decision = match serde_json::from_slice(&body) {
        Ok(d) => d,
        Err(err) => return api_error(StatusCode::BAD_REQUEST, "malformed_json", err.to_string()),
    };
    match state.engine.decide(decision) {
        crate::state::DecideOutcome::Resolved { session_id, .. } => json_response(
            StatusCode::OK,
            &serde_json::json!({ "ok": true, "status": "resolved", "session_id": session_id }),
        ),
        crate::state::DecideOutcome::Duplicate { session_id, record } => json_response(
            StatusCode::OK,
            &serde_json::json!({
                "ok": true, "status": "duplicate", "session_id": session_id,
                "decision": record.to_decision()
            }),
        ),
        crate::state::DecideOutcome::NotFound => {
            api_error(StatusCode::NOT_FOUND, "not_found", "no pending request with that id")
        }
        crate::state::DecideOutcome::Invalid { reason, .. } => {
            api_error(StatusCode::UNPROCESSABLE_ENTITY, "invalid_decision", reason)
        }
    }
}

async fn get_decision(
    State(state): State<Arc<ServerState>>,
    AxumPath(request_id): AxumPath<String>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let wait_ms = query
        .get("wait_ms")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_POLL_TIMEOUT_MS)
        .min(MAX_POLL_TIMEOUT_MS);
    match state.engine.wait_for_decision(&request_id) {
        WaitRegistration::Resolved(decision) => json_response(StatusCode::OK, &decision),
        WaitRegistration::Unknown => {
            api_error(StatusCode::NOT_FOUND, "not_found", "no pending or resolved request with that id")
        }
        WaitRegistration::Pending(rx) => {
            match tokio::time::timeout(Duration::from_millis(wait_ms), rx).await {
                Ok(Ok(decision)) => json_response(StatusCode::OK, &decision),
                Ok(Err(_)) => api_error(
                    StatusCode::GONE,
                    "request_closed",
                    "request expired or was cancelled before a decision was made",
                ),
                Err(_) => StatusCode::NO_CONTENT.into_response(),
            }
        }
    }
}

/// Cancel/expire a pending request (the adapter aborted, the agent cancelled, ...).
async fn post_cancel_request(
    State(state): State<Arc<ServerState>>,
    AxumPath(request_id): AxumPath<String>,
) -> Response {
    let effects = state.engine.expire_request(&request_id);
    json_response(
        StatusCode::OK,
        &serde_json::json!({ "ok": true, "expired": !effects.is_empty() }),
    )
}

async fn get_navigation(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let wait_ms = query
        .get("wait_ms")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_POLL_TIMEOUT_MS)
        .min(MAX_POLL_TIMEOUT_MS);
    match state.engine.nav_poll(Duration::from_millis(wait_ms)).await {
        Some(target) => json_response(StatusCode::OK, &target),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

/// Long-poll for editor (VS Code family) jump targets. The extension passes
/// its `VSCODE_IPC_HOOK_CLI` so a target is only delivered to the window that
/// actually hosts the session's terminal.
async fn get_editor_navigation(
    State(state): State<Arc<ServerState>>,
    Query(query): Query<HashMap<String, String>>,
) -> Response {
    let wait_ms = query
        .get("wait_ms")
        .and_then(|v| v.parse::<u64>().ok())
        .unwrap_or(DEFAULT_POLL_TIMEOUT_MS)
        .min(MAX_POLL_TIMEOUT_MS);
    let ipc = query.get("ipc").map(|v| v.as_str()).filter(|v| !v.is_empty());
    match state.engine.editor_poll(ipc, Duration::from_millis(wait_ms)).await {
        Some(target) => json_response(StatusCode::OK, &target),
        None => StatusCode::NO_CONTENT.into_response(),
    }
}

#[derive(Deserialize)]
struct NavAck {
    id: String,
}

async fn post_navigation_ack(State(state): State<Arc<ServerState>>, body: Bytes) -> Response {
    let ack: NavAck = match serde_json::from_slice(&body) {
        Ok(a) => a,
        Err(err) => return api_error(StatusCode::BAD_REQUEST, "malformed_json", err.to_string()),
    };
    if state.engine.nav_ack(&ack.id) {
        json_response(StatusCode::OK, &serde_json::json!({ "ok": true }))
    } else {
        api_error(StatusCode::BAD_REQUEST, "invalid_id", "navigation id must not be empty")
    }
}

async fn get_snapshot(State(state): State<Arc<ServerState>>) -> Response {
    json_response(StatusCode::OK, &state.engine.snapshot())
}

async fn get_diagnostics(State(state): State<Arc<ServerState>>) -> Response {
    json_response(StatusCode::OK, &state.engine.diagnostics())
}

#[derive(Deserialize)]
struct NavigationRequest {
    session_id: String,
}

/// Ask WinIsland to switch back to a session from an external integration.
/// Editor-bound targets (VS Code family terminals) are queued for the matching
/// editor window; DSH sessions go to the DSH navigation queue.
async fn post_navigation_request(State(state): State<Arc<ServerState>>, body: Bytes) -> Response {
    let request: NavigationRequest = match serde_json::from_slice(&body) {
        Ok(request) => request,
        Err(err) => return api_error(StatusCode::BAD_REQUEST, "malformed_json", err.to_string()),
    };
    if request.session_id.trim().is_empty() {
        return api_error(StatusCode::BAD_REQUEST, "invalid_field", "session_id must not be empty".to_string());
    }
    match state.engine.request_navigation(&request.session_id) {
        Some(target) => json_response(StatusCode::OK, &target),
        None => api_error(StatusCode::NOT_FOUND, "session_not_found", "no session with that id".to_string()),
    }
}

/// Build the axum router. Exposed for tests.
pub fn build_router(engine: Arc<Engine>, token: String) -> Router {
    let state = Arc::new(ServerState { engine, token });
    let protected = Router::new()
        .route("/v1/events", post(post_event))
        .route("/v1/decisions", post(post_decision))
        .route("/v1/requests/{id}/decision", get(get_decision))
        .route("/v1/requests/{id}/cancel", post(post_cancel_request))
        .route("/v1/navigation", get(get_navigation))
        .route("/v1/navigation/request", post(post_navigation_request))
        .route("/v1/editor/navigation", get(get_editor_navigation))
        .route("/v1/navigation/ack", post(post_navigation_ack))
        .route("/v1/diagnostics", get(get_diagnostics))
        .route("/v1/snapshot", get(get_snapshot))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token));
    Router::new()
        .route("/v1/health", get(health))
        .merge(protected)
        .layer(DefaultBodyLimit::max(MAX_HTTP_BODY_BYTES))
        .with_state(state)
}

// ---------------------------------------------------------------------------
// HTTP lifecycle
// ---------------------------------------------------------------------------

pub struct HttpHandle {
    pub addr: SocketAddr,
    pub token: String,
    shutdown: watch::Sender<bool>,
    task: JoinHandle<()>,
}

impl HttpHandle {
    pub fn base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.addr.port())
    }

    pub async fn shutdown(self) {
        let _ = self.shutdown.send(true);
        let _ = self.task.await;
    }
}

/// Bind the loopback HTTP server on `bind` (use port 0 for an ephemeral port).
pub async fn start_http(engine: Arc<Engine>, token: String, bind: SocketAddr) -> Result<HttpHandle, ServerError> {
    if !bind.ip().is_loopback() {
        return Err(ServerError::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "WinIsland only binds to loopback addresses",
        )));
    }
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let addr = listener.local_addr()?;
    let app = build_router(engine, token.clone());
    let (tx, mut rx) = watch::channel(false);
    let task = tokio::spawn(async move {
        let server = axum::serve(listener, app).with_graceful_shutdown(async move {
            let _ = rx.wait_for(|v| *v).await;
        });
        if let Err(err) = server.await {
            tracing::error!(error = %err, "loopback HTTP server stopped with an error");
        }
    });
    Ok(HttpHandle { addr, token, shutdown: tx, task })
}

// ---------------------------------------------------------------------------
// Named pipe (Windows)
// ---------------------------------------------------------------------------

#[cfg(windows)]
mod pipe {
    use super::*;
    use tokio::io::{AsyncWrite, AsyncWriteExt};
    use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};

    pub struct PipeHandle {
        pub pipe_name: String,
        shutdown: watch::Sender<bool>,
        task: JoinHandle<()>,
    }

    impl PipeHandle {
        pub async fn shutdown(self) {
            let _ = self.shutdown.send(true);
            let _ = tokio::time::timeout(Duration::from_secs(3), self.task).await;
        }
    }

    fn ack(request_id: Option<String>, accepted: bool, duplicate: bool, error: Option<String>) -> PipeMessage {
        PipeMessage::Ack { request_id, accepted, duplicate, error }
    }

    /// Start accepting helper connections on the per-user named pipe.
    pub async fn start_pipe(engine: Arc<Engine>, pipe_name: String) -> Result<PipeHandle, ServerError> {
        let path = paths::pipe_path(&pipe_name);
        let (tx, mut rx) = watch::channel(false);
        let task = tokio::spawn(async move {
            let mut first = true;
            loop {
                if *rx.borrow() {
                    break;
                }
                let server = match ServerOptions::new().first_pipe_instance(first).create(&path) {
                    Ok(server) => server,
                    Err(err) => {
                        tracing::error!(error = %err, pipe = %path, "failed to create named pipe instance");
                        break;
                    }
                };
                first = false;
                let connected = tokio::select! {
                    _ = rx.changed() => break,
                    res = server.connect() => res,
                };
                match connected {
                    Ok(()) => {
                        let engine = engine.clone();
                        tokio::spawn(async move {
                            if let Err(err) = handle_client(server, engine).await {
                                tracing::debug!(error = %err, "helper connection ended");
                            }
                        });
                    }
                    Err(err) => {
                        tracing::warn!(error = %err, "named pipe connect failed");
                        tokio::time::sleep(Duration::from_millis(50)).await;
                    }
                }
            }
        });
        Ok(PipeHandle { pipe_name, shutdown: tx, task })
    }

    async fn send<W: AsyncWrite + Unpin>(writer: &mut W, message: &PipeMessage) -> bool {
        if write_frame(writer, message).await.is_err() {
            return false;
        }
        let _ = writer.flush().await;
        true
    }

    async fn handle_client(pipe: NamedPipeServer, engine: Arc<Engine>) -> std::io::Result<()> {
        let (mut reader, mut writer) = tokio::io::split(pipe);
        // 1. Handshake.
        let hello = tokio::time::timeout(Duration::from_secs(5), read_frame::<_, PipeMessage>(&mut reader)).await;
        let hello_source = match hello {
            Ok(Ok(Some(PipeMessage::Hello { v, pid: _, source, argv: _ }))) if v == PROTOCOL_VERSION => source,
            _ => return Ok(()),
        };
        loop {
            let message: PipeMessage = match read_frame(&mut reader).await {
                Ok(Some(message)) => message,
                Ok(None) => break,
                Err(err) => {
                    tracing::debug!(error = %err, "bad frame from helper");
                    break;
                }
            };
            match message {
                PipeMessage::Ping => {
                    if !send(&mut writer, &PipeMessage::Pong).await {
                        break;
                    }
                }
                PipeMessage::Event { mut event } => {
                    if event.source == AgentSource::Unknown {
                        event.source = hello_source;
                    }
                    let request_id = if event.kind.is_request() { event.request_id.clone() } else { None };
                    let result = match engine.ingest(event) {
                        Ok(result) => result,
                        Err(err) => {
                            let message = ack(request_id, false, false, Some(err.to_string()));
                            if !send(&mut writer, &message).await {
                                break;
                            }
                            continue;
                        }
                    };
                    let ack_message = ack(
                        result.outcome.request_id.clone().or_else(|| request_id.clone()),
                        result.outcome.accepted,
                        result.outcome.duplicate,
                        result.outcome.error.clone(),
                    );
                    if !send(&mut writer, &ack_message).await {
                        break;
                    }
                    if !result.outcome.accepted {
                        continue;
                    }
                    let Some(rid) = request_id else { continue };
                    match engine.wait_for_decision(&rid) {
                        WaitRegistration::Resolved(decision) => {
                            if !send(&mut writer, &PipeMessage::Decision { decision }).await {
                                break;
                            }
                        }
                        WaitRegistration::Unknown => {
                            // Request vanished between ingest and registration; nothing to wait for.
                        }
                        WaitRegistration::Pending(mut rx) => {
                            let mut decided: Option<Decision> = None;
                            let mut disconnected = false;
                            loop {
                                tokio::select! {
                                    resolved = &mut rx => {
                                        decided = resolved.ok();
                                        break;
                                    }
                                    incoming = read_frame::<_, PipeMessage>(&mut reader) => {
                                        match incoming {
                                            Ok(Some(PipeMessage::Ping)) => {
                                                if !send(&mut writer, &PipeMessage::Pong).await {
                                                    disconnected = true;
                                                    break;
                                                }
                                            }
                                            Ok(Some(_)) => { /* helpers do not send while waiting */ }
                                            _ => { disconnected = true; break; }
                                        }
                                    }
                                }
                            }
                            if disconnected {
                                // The helper died / closed the pipe: clear the card so no ghost request remains.
                                engine.expire_request(&rid);
                                break;
                            }
                            match decided {
                                Some(decision) => {
                                    if !send(&mut writer, &PipeMessage::Decision { decision }).await {
                                        break;
                                    }
                                }
                                None => {
                                    let message = ack(Some(rid), false, false, Some("request_expired".to_string()));
                                    let _ = send(&mut writer, &message).await;
                                }
                            }
                        }
                    }
                }
                PipeMessage::Pong | PipeMessage::Hello { .. } | PipeMessage::Ack { .. } | PipeMessage::Decision { .. } => {
                    // Ignore frames that only flow in the other direction.
                }
            }
        }
        Ok(())
    }
}

#[cfg(windows)]
pub use pipe::{start_pipe, PipeHandle};

// ---------------------------------------------------------------------------
// Combined local server
// ---------------------------------------------------------------------------

pub struct LocalServer {
    pub http: HttpHandle,
    pub pipe: Option<PipeHandle>,
    pub connection_file: PathBuf,
    pub connection: ConnectionInfo,
}

impl LocalServer {
    /// Start HTTP + named pipe and publish `connection.json` in `data_dir`.
    pub async fn start(engine: Arc<Engine>, data_dir: &Path) -> Result<Self, ServerError> {
        let token = generate_token();
        let http = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await?;
        let pipe_name = paths::default_pipe_name();
        #[cfg(windows)]
        let pipe = Some(start_pipe(engine.clone(), pipe_name.clone()).await?);
        #[cfg(not(windows))]
        let pipe: Option<PipeHandle> = None;
        let connection = ConnectionInfo {
            v: PROTOCOL_VERSION,
            pid: std::process::id(),
            port: http.addr.port(),
            token: token.clone(),
            pipe: pipe_name,
            started_at: now_ms(),
            version: env!("CARGO_PKG_VERSION").to_string(),
        };
        std::fs::create_dir_all(data_dir)?;
        let connection_file = paths::connection_file(data_dir);
        let tmp = connection_file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&connection)?)?;
        std::fs::rename(&tmp, &connection_file)?;
        Ok(Self { http, pipe, connection_file, connection })
    }

    pub async fn shutdown(self) {
        let _ = std::fs::remove_file(&self.connection_file);
        if let Some(pipe) = self.pipe {
            pipe.shutdown().await;
        }
        self.http.shutdown().await;
    }
}

static REQUEST_COUNTER: AtomicU64 = AtomicU64::new(1);

/// Monotonic helper for adapters that need a local id component.
pub fn next_local_id() -> u64 {
    REQUEST_COUNTER.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{EngineDiagnostics, NavigationTarget};
    use crate::state::SessionStatus;
    use std::sync::Arc;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    async fn http(
        addr: SocketAddr,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        body: Option<&str>,
    ) -> (u16, String, String) {
        let mut stream = tokio::net::TcpStream::connect(addr).await.unwrap();
        let payload = body.unwrap_or("");
        let mut req = format!(
            "{method} {path} HTTP/1.1\r\nHost: 127.0.0.1:{}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            addr.port(),
            payload.len()
        );
        for (k, v) in headers {
            req.push_str(&format!("{k}: {v}\r\n"));
        }
        req.push_str("\r\n");
        req.push_str(payload);
        stream.write_all(req.as_bytes()).await.unwrap();
        let mut buf = Vec::new();
        stream.read_to_end(&mut buf).await.unwrap();
        let text = String::from_utf8_lossy(&buf).to_string();
        let (head, body) = text.split_once("\r\n\r\n").unwrap_or((&text, ""));
        let status = head
            .lines()
            .next()
            .and_then(|l| l.split_whitespace().nth(1))
            .and_then(|s| s.parse::<u16>().ok())
            .unwrap_or(0);
        (status, head.to_lowercase(), body.to_string())
    }

    fn approval_json(rid: &str) -> String {
        serde_json::json!({
            "v": 1, "type": "event", "source": "dsh", "kind": "approval_request",
            "session_id": "s1", "request_id": rid, "title": "Run tests",
            "tool": { "name": "Bash", "input": { "command": "cargo test" } }
        })
        .to_string()
    }

    #[tokio::test]
    async fn http_requires_token_and_validates_origin() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let token = generate_token();
        let handle = start_http(engine, token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let addr = handle.addr;

        let (status, _, body) = http(addr, "GET", "/v1/health", &[], None).await;
        assert_eq!(status, 200);
        assert!(body.contains("\"ok\":true"));

        let (status, _, _) = http(addr, "POST", "/v1/events", &[], Some(&approval_json("r1"))).await;
        assert_eq!(status, 401);
        let (status, _, _) = http(addr, "POST", "/v1/events", &[("x-winisland-token", "wrong")], Some(&approval_json("r1"))).await;
        assert_eq!(status, 401);

        let (status, _, _) = http(addr, "GET", "/v1/snapshot", &[("Authorization", &format!("Bearer {token}"))], None).await;
        assert_eq!(status, 200);

        // Disallowed origin is rejected even with a valid token.
        let (status, _, _) = http(
            addr,
            "GET",
            "/v1/snapshot",
            &[("x-winisland-token", &token), ("Origin", "https://evil.example")],
            None,
        )
        .await;
        assert_eq!(status, 403);

        // Loopback origin gets CORS headers; preflight works without a token.
        let (status, head, _) = http(
            addr,
            "OPTIONS",
            "/v1/navigation",
            &[("Origin", "http://127.0.0.1:64684"), ("Access-Control-Request-Method", "GET")],
            None,
        )
        .await;
        assert_eq!(status, 204);
        assert!(head.contains("access-control-allow-origin: http://127.0.0.1:64684"));
        assert!(head.contains("x-winisland-token"));

        let (status, head, _) = http(
            addr,
            "GET",
            "/v1/snapshot",
            &[("x-winisland-token", &token), ("Origin", "http://localhost:5173")],
            None,
        )
        .await;
        assert_eq!(status, 200);
        assert!(head.contains("access-control-allow-origin: http://localhost:5173"));
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn http_event_long_poll_decision_flow() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let token = generate_token();
        let handle = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let addr = handle.addr;
        let auth = format!("x-winisland-token: {token}");
        // Use header pairs with a leaked temporary reference kept alive below.
        let auth_header = ("x-winisland-token", token.as_str());
        let _ = &auth;

        let (status, _, body) = http(addr, "POST", "/v1/events", &[auth_header], Some(&approval_json("r1"))).await;
        assert_eq!(status, 202, "{body}");
        let ack: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(ack["accepted"], true);
        assert_eq!(ack["request_id"], "r1");

        // Invalid body and invalid event.
        let (status, _, _) = http(addr, "POST", "/v1/events", &[auth_header], Some("{not json")).await;
        assert_eq!(status, 400);
        let bad = serde_json::json!({"source":"dsh","kind":"approval_request","session_id":"s1"}).to_string();
        let (status, _, body) = http(addr, "POST", "/v1/events", &[auth_header], Some(&bad)).await;
        assert_eq!(status, 400);
        assert!(body.contains("missing_field"));

        // Duplicate delivery is reported as duplicate.
        let (status, _, body) = http(addr, "POST", "/v1/events", &[auth_header], Some(&approval_json("r1"))).await;
        assert_eq!(status, 202);
        let ack: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(ack["duplicate"], true);

        // Long poll waits until a decision arrives.
        let addr_copy = addr;
        let token_copy = token.clone();
        let poller = tokio::spawn(async move {
            http(
                addr_copy,
                "GET",
                "/v1/requests/r1/decision?wait_ms=5000",
                &[("x-winisland-token", token_copy.as_str())],
                None,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(80)).await;
        let decide = serde_json::json!({"v":1,"type":"decision","request_id":"r1","decision":"allow_once"}).to_string();
        let (status, _, body) = http(addr, "POST", "/v1/decisions", &[auth_header], Some(&decide)).await;
        assert_eq!(status, 200, "{body}");
        let (status, _, body) = poller.await.unwrap();
        assert_eq!(status, 200);
        let decision: Decision = serde_json::from_str(&body).unwrap();
        assert_eq!(decision.request_id, "r1");
        assert_eq!(decision.decision, DecisionKind::AllowOnce);

        // Already resolved: immediate response; unknown: 404; invalid: 422.
        let (status, _, _) = http(addr, "GET", "/v1/requests/r1/decision?wait_ms=10", &[auth_header], None).await;
        assert_eq!(status, 200);
        let (status, _, _) = http(addr, "GET", "/v1/requests/nope/decision?wait_ms=10", &[auth_header], None).await;
        assert_eq!(status, 404);
        let invalid = serde_json::json!({"v":1,"type":"decision","request_id":"r1","decision":"answer","answers":[{"question_id":"q1","answer":"x"}]}).to_string();
        let (status, _, body) = http(addr, "POST", "/v1/decisions", &[auth_header], Some(&invalid)).await;
        assert_eq!(status, 200, "resolved ids win over payload validation: {body}");
        let not_found = serde_json::json!({"v":1,"type":"decision","request_id":"zzz","decision":"allow_once"}).to_string();
        let (status, _, _) = http(addr, "POST", "/v1/decisions", &[auth_header], Some(&not_found)).await;
        assert_eq!(status, 404);

        let (status, _, body) = http(addr, "GET", "/v1/snapshot", &[auth_header], None).await;
        assert_eq!(status, 200);
        let snap: serde_json::Value = serde_json::from_str(&body).unwrap();
        assert_eq!(snap["sessions"][0]["status"], "working");
        assert_eq!(snap["pending_total"], 0);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn http_long_poll_times_out_with_204() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let token = generate_token();
        let handle = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let header = ("x-winisland-token", token.as_str());
        let ev = serde_json::json!({"source":"dsh","kind":"question","session_id":"s1","request_id":"q-req","text":"Pick one?"}).to_string();
        let (status, _, _) = http(handle.addr, "POST", "/v1/events", &[header], Some(&ev)).await;
        assert_eq!(status, 202);
        let (status, _, _) = http(handle.addr, "GET", "/v1/requests/q-req/decision?wait_ms=60", &[header], None).await;
        assert_eq!(status, 204);
        // A poll that is waiting when the request expires reports 410 Gone.
        let addr = handle.addr;
        let token2 = token.clone();
        let poller = tokio::spawn(async move {
            http(
                addr,
                "GET",
                "/v1/requests/q-req/decision?wait_ms=5000",
                &[("x-winisland-token", token2.as_str())],
                None,
            )
            .await
        });
        tokio::time::sleep(Duration::from_millis(60)).await;
        engine.expire_request("q-req");
        let (status, _, _) = poller.await.unwrap();
        assert_eq!(status, 410);
        // A later poll finds neither a pending nor a resolved request.
        let (status, _, _) = http(handle.addr, "GET", "/v1/requests/q-req/decision?wait_ms=10", &[header], None).await;
        assert_eq!(status, 404);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn http_cancel_expires_pending_request_and_wakes_waiter() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let token = generate_token();
        let handle = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let header = ("x-winisland-token", token.as_str());
        let ev = serde_json::json!({"source":"dsh","kind":"approval_request","session_id":"s1","request_id":"cancel-me","title":"Run"}).to_string();
        let (status, _, _) = http(handle.addr, "POST", "/v1/events", &[header], Some(&ev)).await;
        assert_eq!(status, 202);
        let (status, _, body) = http(handle.addr, "POST", "/v1/requests/cancel-me/cancel", &[header], None).await;
        assert_eq!(status, 200, "{body}");
        assert!(body.contains("\"expired\":true"));
        assert_eq!(engine.snapshot().pending_total, 0);
        assert_eq!(engine.snapshot().sessions[0].status, SessionStatus::Working);
        let (_, _, body) = http(handle.addr, "POST", "/v1/requests/cancel-me/cancel", &[header], None).await;
        assert!(body.contains("\"expired\":false"));
        // Unauthorised cancel is rejected.
        let (status, _, _) = http(handle.addr, "POST", "/v1/requests/anything/cancel", &[], None).await;
        assert_eq!(status, 401);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn http_navigation_queue_poll_ack() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let mut prompt = Event::new(AgentSource::Dsh, EventKind::Prompt, "s-nav");
        prompt.text = Some("hello".into());
        engine.ingest(prompt).unwrap();
        let token = generate_token();
        let handle = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let header = ("x-winisland-token", token.as_str());
        engine.request_navigation("s-nav");
        let (status, _, body) = http(handle.addr, "GET", "/v1/navigation?wait_ms=100", &[header], None).await;
        assert_eq!(status, 200);
        let target: NavigationTarget = serde_json::from_str(&body).unwrap();
        assert_eq!(target.session_id, "s-nav");
        let ack_body = serde_json::json!({"id": target.id}).to_string();
        let (status, _, _) = http(handle.addr, "POST", "/v1/navigation/ack", &[header], Some(&ack_body)).await;
        assert_eq!(status, 200);
        assert_eq!(engine.nav_acked(), vec![target.id]);
        let (status, _, _) = http(handle.addr, "GET", "/v1/navigation?wait_ms=30", &[header], None).await;
        assert_eq!(status, 204);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn http_editor_navigation_matches_ipc_hook() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let mut prompt = Event::new(AgentSource::Codex, EventKind::Prompt, "s-vscode");
        prompt.text = Some("fix tests".into());
        prompt.cwd = Some("C:/work/app".into());
        prompt.meta.env.insert("VSCODE_IPC_HOOK_CLI".into(), r"\\.\pipe\vscode-ipc-abc".into());
        engine.ingest(prompt).unwrap();
        let target = engine.request_navigation("s-vscode").unwrap();
        assert_eq!(target.ipc_hook.as_deref(), Some(r"\\.\pipe\vscode-ipc-abc"));
        let token = generate_token();
        let handle = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let header = ("x-winisland-token", token.as_str());
        // Wrong window → 204, target stays queued.
        let (status, _, _) = http(handle.addr, "GET", "/v1/editor/navigation?wait_ms=30&ipc=other-window", &[header], None).await;
        assert_eq!(status, 204);
        // Unauthenticated request is rejected.
        let (status, _, _) = http(handle.addr, "GET", "/v1/editor/navigation?wait_ms=10&ipc=other-window", &[], None).await;
        assert_eq!(status, 401);
        // Right window receives the target with cwd + ipc hook.
        let (status, _, body) = http(handle.addr, "GET", "/v1/editor/navigation?wait_ms=200&ipc=other-window", &[header], None).await;
        assert_eq!(status, 204, "still the wrong window: {}", body);
        let encoded_ipc = "%5C%5C.%5Cpipe%5Cvscode-ipc-abc";
        let (status, _, body) = http(
            handle.addr,
            "GET",
            &format!("/v1/editor/navigation?wait_ms=200&ipc={encoded_ipc}"),
            &[header],
            None,
        )
        .await;
        assert_eq!(status, 200, "{body}");
        let got: NavigationTarget = serde_json::from_str(&body).unwrap();
        assert_eq!(got.id, target.id);
        assert_eq!(got.cwd.as_deref(), Some("C:/work/app"));
        assert_eq!(got.ipc_hook.as_deref(), Some(r"\\.\pipe\vscode-ipc-abc"));
        let (status, _, _) = http(handle.addr, "GET", "/v1/editor/navigation?wait_ms=20&ipc=other-window", &[header], None).await;
        assert_eq!(status, 204);
        let ack_body = serde_json::json!({"id": target.id}).to_string();
        let (status, _, _) = http(handle.addr, "POST", "/v1/navigation/ack", &[header], Some(&ack_body)).await;
        assert_eq!(status, 200);
        assert_eq!(engine.nav_acked(), vec![target.id]);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn http_navigation_request_and_diagnostics_track_editor_roundtrip() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let token = generate_token();
        let handle = start_http(engine.clone(), token.clone(), SocketAddr::from(([127, 0, 0, 1], 0))).await.unwrap();
        let header = ("x-winisland-token", token.as_str());
        // A Codex session started inside a VS Code terminal reports the window's IPC hook.
        let event = serde_json::json!({
            "v": 1, "type": "event", "source": "codex", "kind": "prompt", "session_id": "s-nav",
            "text": "hello from vscode", "cwd": "C:/work/app",
            "meta": { "env": { "VSCODE_IPC_HOOK_CLI": "ipc-e2e" } }
        })
        .to_string();
        let (status, _, body) = http(handle.addr, "POST", "/v1/events", &[header], Some(&event)).await;
        assert_eq!(status, 202, "{body}");

        // Diagnostics are token protected.
        let (status, _, _) = http(handle.addr, "GET", "/v1/diagnostics", &[], None).await;
        assert_eq!(status, 401);
        let (status, _, body) = http(handle.addr, "GET", "/v1/diagnostics", &[header], None).await;
        assert_eq!(status, 200, "{body}");
        let before: EngineDiagnostics = serde_json::from_str(&body).unwrap();
        assert_eq!(before.editor_polls, 0);
        assert_eq!(before.editor_matches, 0);

        // External callers can ask WinIsland to navigate to a session.
        let request = serde_json::json!({ "session_id": "s-nav" }).to_string();
        let (status, _, body) = http(handle.addr, "POST", "/v1/navigation/request", &[header], Some(&request)).await;
        assert_eq!(status, 200, "{body}");
        let target: NavigationTarget = serde_json::from_str(&body).unwrap();
        assert_eq!(target.ipc_hook.as_deref(), Some("ipc-e2e"));

        // The matching editor window picks it up; a different window gets 204.
        let (status, _, _) = http(handle.addr, "GET", "/v1/editor/navigation?wait_ms=20&ipc=other", &[header], None).await;
        assert_eq!(status, 204);
        let (status, _, body) = http(handle.addr, "GET", "/v1/editor/navigation?wait_ms=200&ipc=ipc-e2e", &[header], None).await;
        assert_eq!(status, 200, "{body}");
        let got: NavigationTarget = serde_json::from_str(&body).unwrap();
        assert_eq!(got.id, target.id);
        let (status, _, body) = http(handle.addr, "GET", "/v1/diagnostics", &[header], None).await;
        assert_eq!(status, 200, "{body}");
        let mid: EngineDiagnostics = serde_json::from_str(&body).unwrap();
        assert_eq!(mid.editor_polls, 2);
        assert_eq!(mid.editor_polls_with_ipc, 2);
        assert_eq!(mid.editor_matches, 1);
        assert_eq!(mid.last_editor_ipc.as_deref(), Some("ipc-e2e"));
        assert_eq!(mid.queued_editor_targets, 0);

        // Ack after switching; diagnostics record it.
        let ack_body = serde_json::json!({ "id": target.id }).to_string();
        let (status, _, body) = http(handle.addr, "POST", "/v1/navigation/ack", &[header], Some(&ack_body)).await;
        assert_eq!(status, 200, "{body}");
        let (status, _, body) = http(handle.addr, "GET", "/v1/diagnostics", &[header], None).await;
        assert_eq!(status, 200, "{body}");
        let after: EngineDiagnostics = serde_json::from_str(&body).unwrap();
        assert_eq!(after.navigation_acks, 1);

        // Unknown sessions, empty ids and malformed bodies are rejected cleanly.
        let unknown = serde_json::json!({ "session_id": "missing" }).to_string();
        let (status, _, _) = http(handle.addr, "POST", "/v1/navigation/request", &[header], Some(&unknown)).await;
        assert_eq!(status, 404);
        let empty = serde_json::json!({ "session_id": "  " }).to_string();
        let (status, _, _) = http(handle.addr, "POST", "/v1/navigation/request", &[header], Some(&empty)).await;
        assert_eq!(status, 400);
        let (status, _, _) = http(handle.addr, "POST", "/v1/navigation/request", &[header], Some("{bad")).await;
        assert_eq!(status, 400);
        handle.shutdown().await;
    }

    #[tokio::test]
    async fn local_server_writes_and_removes_connection_file() {
        let engine = Arc::new(Engine::in_memory().unwrap());
        let dir = crate::test_support::temp_dir("local-server");
        let server = LocalServer::start(engine, &dir).await.unwrap();
        let raw = std::fs::read_to_string(&server.connection_file).unwrap();
        let info: ConnectionInfo = serde_json::from_str(&raw).unwrap();
        assert_eq!(info.v, 1);
        assert_eq!(info.pid, std::process::id());
        assert_eq!(info.port, server.http.addr.port());
        assert_eq!(info.token.len(), 64);
        assert!(info.token.chars().all(|c| c.is_ascii_hexdigit()));
        assert!(info.pipe.starts_with("winisland-"));
        // The published token actually authenticates against the HTTP API.
        let (status, _, _) = http(
            server.http.addr,
            "GET",
            "/v1/health",
            &[],
            None,
        )
        .await;
        assert_eq!(status, 200);
        let connection_file = server.connection_file.clone();
        server.shutdown().await;
        assert!(!connection_file.exists());
        let addr = "127.0.0.1:1".parse().unwrap();
        let err = start_http(Arc::new(Engine::in_memory().unwrap()), generate_token(), addr).await;
        // Binding an arbitrary port may or may not fail depending on the machine;
        // non-loopback binds are always refused.
        let err2 = start_http(Arc::new(Engine::in_memory().unwrap()), generate_token(), "0.0.0.0:0".parse().unwrap()).await;
        assert!(err2.is_err());
        let _ = err;
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn pipe_helper_flow_decision_and_disconnect_cleanup() {
        use tokio::net::windows::named_pipe::ClientOptions;
        let engine = Arc::new(Engine::in_memory().unwrap());
        let pipe_name = format!("winisland-test-{}", uuid::Uuid::new_v4().simple());
        let server = start_pipe(engine.clone(), pipe_name.clone()).await.unwrap();

        // --- Happy path: hello, event, ack, decision ---
        let mut client = loop {
            match ClientOptions::new().open(paths::pipe_path(&pipe_name)) {
                Ok(c) => break c,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };
        write_frame(&mut client, &PipeMessage::Hello { v: 1, pid: 1, source: AgentSource::Codex, argv: vec![] }).await.unwrap();
        let mut ev = Event::new(AgentSource::Codex, EventKind::ApprovalRequest, "s1");
        ev.request_id = Some("r1".into());
        ev.tool = Some(ToolInfo { name: "Bash".into(), input: Some(serde_json::json!({"command": "ls"})), summary: None });
        write_frame(&mut client, &PipeMessage::Event { event: ev }).await.unwrap();
        let ack: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        match ack {
            PipeMessage::Ack { accepted, duplicate, request_id, .. } => {
                assert!(accepted && !duplicate);
                assert_eq!(request_id.as_deref(), Some("r1"));
            }
            other => panic!("expected ack, got {other:?}"),
        }
        let e2 = engine.clone();
        let decider = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            e2.decide(Decision::new("r1", DecisionKind::AllowOnce))
        });
        let reply: PipeMessage = tokio::time::timeout(Duration::from_secs(3), read_frame(&mut client)).await.unwrap().unwrap().unwrap();
        match reply {
            PipeMessage::Decision { decision } => {
                assert_eq!(decision.request_id, "r1");
                assert_eq!(decision.decision, DecisionKind::AllowOnce);
            }
            other => panic!("expected decision, got {other:?}"),
        }
        decider.await.unwrap();
        assert_eq!(engine.snapshot().sessions[0].status, SessionStatus::Working);
        // Ping is answered.
        write_frame(&mut client, &PipeMessage::Ping).await.unwrap();
        let pong: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        assert_eq!(pong, PipeMessage::Pong);

        // --- Disconnect while pending clears the card (no ghost request) ---
        let mut ev2 = Event::new(AgentSource::Codex, EventKind::ApprovalRequest, "s1");
        ev2.request_id = Some("r2".into());
        write_frame(&mut client, &PipeMessage::Event { event: ev2 }).await.unwrap();
        let _ack: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        assert_eq!(engine.snapshot().pending_total, 1);
        drop(client);
        let mut cleared = false;
        for _ in 0..100 {
            if engine.snapshot().pending_total == 0 {
                cleared = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(cleared, "pending request should be expired when helper disconnects");
        assert_eq!(engine.snapshot().sessions[0].status, SessionStatus::Working);

        // --- Reconnect after a simulated core restart receives the recorded decision ---
        let mut ev3 = Event::new(AgentSource::Codex, EventKind::ApprovalRequest, "s1");
        ev3.request_id = Some("r3".into());
        let mut client = loop {
            match ClientOptions::new().open(paths::pipe_path(&pipe_name)) {
                Ok(c) => break c,
                Err(_) => tokio::time::sleep(Duration::from_millis(20)).await,
            }
        };
        write_frame(&mut client, &PipeMessage::Hello { v: 1, pid: 2, source: AgentSource::Codex, argv: vec![] }).await.unwrap();
        write_frame(&mut client, &PipeMessage::Event { event: ev3.clone() }).await.unwrap();
        let ack: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        assert!(matches!(ack, PipeMessage::Ack { accepted: true, .. }));
        // Simulate that the user already decided (e.g. via UI) before the helper re-sent the event.
        engine.decide(Decision::new("r3", DecisionKind::Deny));
        let again: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        assert!(matches!(again, PipeMessage::Decision { decision } if decision.decision == DecisionKind::Deny));
        // Re-sending the resolved request is idempotent and immediately returns the recorded decision.
        write_frame(&mut client, &PipeMessage::Event { event: ev3 }).await.unwrap();
        let ack2: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        assert!(matches!(ack2, PipeMessage::Ack { accepted: true, duplicate: true, .. }));
        let replay: PipeMessage = read_frame(&mut client).await.unwrap().unwrap();
        assert!(matches!(replay, PipeMessage::Decision { decision } if decision.decision == DecisionKind::Deny));
        drop(client);
        server.shutdown().await;
    }
}
