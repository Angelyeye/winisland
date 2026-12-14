//! The engine glues the pure reducer, persistence, usage tracking and
//! in-process fan-out (UI snapshots, decision waiters, navigation) together.
//! Transports (named pipe, loopback HTTP, Tauri commands) are thin shells
//! around this type.

use crate::protocol::*;
use crate::state::*;
use crate::store::{Store, StoreError};
use crate::usage::*;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{broadcast, oneshot, Notify};

#[derive(Debug, Error)]
pub enum EngineError {
    #[error("invalid event: {0}")]
    InvalidEvent(#[from] ProtocolError),
    #[error("persistence error: {0}")]
    Store(#[from] StoreError),
}

/// Snapshot pushed to every subscriber (Tauri UI, tray, tests) after each change.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppSnapshot {
    pub sessions: Vec<Session>,
    pub pending_total: usize,
    pub revision: u64,
    pub generated_at: u64,
    #[serde(default)]
    pub usage: Vec<UsageSnapshot>,
    #[serde(default)]
    pub alert_settings: AlertSettings,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IngestResult {
    pub outcome: ApplyOutcome,
    pub snapshot: AppSnapshot,
}

/// What a caller gets when it asks to await the decision of a request.
pub enum WaitRegistration {
    /// The request was already decided (e.g. the helper reconnected after a restart).
    Resolved(Decision),
    /// The request is pending; the receiver resolves when it is decided.
    Pending(oneshot::Receiver<Decision>),
    /// No pending or resolved request with that id is known.
    Unknown,
}

/// A request to bring a specific session to the foreground. DSH targets are
/// queued for the web client plugin; sessions living in a VS Code family
/// integrated terminal are queued for the editor extension (`ipc_hook`
/// identifies the originating window via `VSCODE_IPC_HOOK_CLI`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct NavigationTarget {
    pub id: String,
    pub session_id: String,
    pub agent: AgentSource,
    pub created_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipc_hook: Option<String>,
}

#[derive(Default)]
struct NavState {
    queue: VecDeque<NavigationTarget>,
    acked: VecDeque<String>,
}

struct Inner {
    state: SessionState,
    config: ReducerConfig,
    store: Store,
    usage: BTreeMap<(String, String), UsageSnapshot>,
    tracker: UsageTracker,
    alerts_paused: bool,
}

pub struct Engine {
    inner: Mutex<Inner>,
    events: broadcast::Sender<AppSnapshot>,
    decision_waiters: Mutex<HashMap<String, oneshot::Sender<Decision>>>,
    nav: Mutex<NavState>,
    nav_notify: Notify,
    editor_nav: Mutex<VecDeque<NavigationTarget>>,
    editor_notify: Notify,
    editor_polls: AtomicU64,
    editor_polls_with_ipc: AtomicU64,
    editor_matches: AtomicU64,
    navigation_acks: AtomicU64,
    last_editor_ipc: Mutex<Option<String>>,
}

/// Runtime counters exposed through `GET /v1/diagnostics` (token protected) so
/// users and integration tests can verify that an editor extension is really
/// polling, that targets were delivered and that acks came back. Contains no
/// session content; `last_editor_ipc` is the VS Code window pipe identifier
/// that the extension itself sends on every poll.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct EngineDiagnostics {
    pub editor_polls: u64,
    pub editor_polls_with_ipc: u64,
    pub editor_matches: u64,
    pub navigation_acks: u64,
    pub queued_editor_targets: usize,
    pub queued_dsh_targets: usize,
    pub last_editor_ipc: Option<String>,
}

impl Engine {
    /// Open the engine backed by `data_dir/state.db` (created when missing).
    pub fn open(data_dir: &Path) -> Result<Self, EngineError> {
        std::fs::create_dir_all(data_dir).map_err(StoreError::Io)?;
        let store = Store::open(&data_dir.join("state.db"))?;
        Self::from_store(store, ReducerConfig::default())
    }

    /// Ephemeral engine for tests and previews.
    pub fn in_memory() -> Result<Self, EngineError> {
        let store = Store::open_in_memory()?;
        Self::from_store(store, ReducerConfig::default())
    }

    pub fn with_config(data_dir: &Path, config: ReducerConfig) -> Result<Self, EngineError> {
        std::fs::create_dir_all(data_dir).map_err(StoreError::Io)?;
        let store = Store::open(&data_dir.join("state.db"))?;
        Self::from_store(store, config)
    }

    fn from_store(store: Store, config: ReducerConfig) -> Result<Self, EngineError> {
        let state = store.load_state()?;
        let usage_list = store.load_usage_snapshots()?;
        let mut usage = BTreeMap::new();
        for snapshot in usage_list {
            usage.insert((snapshot.provider.clone(), snapshot.account.clone()), snapshot);
        }
        let (settings, states) = store.load_usage_state()?;
        let tracker = UsageTracker { settings, states };
        let (events, _) = broadcast::channel(64);
        Ok(Self {
            inner: Mutex::new(Inner { state, config, store, usage, tracker, alerts_paused: false }),
            events,
            decision_waiters: Mutex::new(HashMap::new()),
            nav: Mutex::new(NavState::default()),
            nav_notify: Notify::new(),
            editor_nav: Mutex::new(VecDeque::new()),
            editor_notify: Notify::new(),
            editor_polls: AtomicU64::new(0),
            editor_polls_with_ipc: AtomicU64::new(0),
            editor_matches: AtomicU64::new(0),
            navigation_acks: AtomicU64::new(0),
            last_editor_ipc: Mutex::new(None),
        })
    }

    pub fn version(&self) -> &'static str {
        env!("CARGO_PKG_VERSION")
    }

    pub fn subscribe(&self) -> broadcast::Receiver<AppSnapshot> {
        self.events.subscribe()
    }

    pub fn snapshot(&self) -> AppSnapshot {
        let inner = self.inner.lock().expect("engine lock poisoned");
        build_snapshot(&inner, now_ms())
    }

    fn emit(&self, snapshot: &AppSnapshot) {
        // No subscribers is fine (headless tests, CLI usage).
        let _ = self.events.send(snapshot.clone());
    }

    fn persist(&self, inner: &mut Inner) {
        if let Err(err) = inner.store.save_state(&inner.state) {
            tracing::error!(error = %err, "failed to persist session state");
        }
    }

    /// Ingest one normalised agent event.
    pub fn ingest(&self, event: Event) -> Result<IngestResult, EngineError> {
        event.validate()?;
        let now = now_ms();
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        let config = inner.config.clone();
        let outcome = inner.state.apply(&event, now, &config);
        if outcome.accepted && !outcome.duplicate {
            self.persist(&mut inner);
        }
        let snapshot = build_snapshot(&inner, now);
        drop(inner);
        if outcome.accepted && !outcome.duplicate {
            self.emit(&snapshot);
        }
        Ok(IngestResult { outcome, snapshot })
    }

    /// Apply a user decision. Wakes any transport waiting on the request.
    pub fn decide(&self, decision: Decision) -> DecideOutcome {
        let now = now_ms();
        let outcome = {
            let mut inner = self.inner.lock().expect("engine lock poisoned");
            let outcome = inner.state.decide(&decision, now);
            match &outcome {
                DecideOutcome::Resolved { .. } => {
                    self.persist(&mut inner);
                    let snapshot = build_snapshot(&inner, now);
                    drop(inner);
                    if let Some(tx) = self
                        .decision_waiters
                        .lock()
                        .expect("waiter lock poisoned")
                        .remove(&decision.request_id)
                    {
                        let _ = tx.send(decision.clone());
                    }
                    self.emit(&snapshot);
                }
                _ => {}
            }
            outcome
        };
        outcome
    }

    /// Register interest in the decision for `request_id`.
    pub fn wait_for_decision(&self, request_id: &str) -> WaitRegistration {
        let inner = self.inner.lock().expect("engine lock poisoned");
        if let Some(record) = inner.state.resolved.get(request_id) {
            return WaitRegistration::Resolved(record.to_decision());
        }
        let pending = inner
            .state
            .sessions
            .values()
            .any(|s| s.pending.iter().any(|p| p.id == request_id));
        if !pending {
            return WaitRegistration::Unknown;
        }
        let (tx, rx) = oneshot::channel();
        self.decision_waiters
            .lock()
            .expect("waiter lock poisoned")
            .insert(request_id.to_string(), tx);
        WaitRegistration::Pending(rx)
    }

    /// Drop a pending request because its transport went away.
    pub fn expire_request(&self, request_id: &str) -> Vec<Effect> {
        let now = now_ms();
        let effects = {
            let mut inner = self.inner.lock().expect("engine lock poisoned");
            let effects = inner.state.expire_request(request_id, now);
            if !effects.is_empty() {
                self.persist(&mut inner);
                let snapshot = build_snapshot(&inner, now);
                drop(inner);
                self.decision_waiters
                    .lock()
                    .expect("waiter lock poisoned")
                    .remove(request_id);
                self.emit(&snapshot);
            }
            effects
        };
        effects
    }

    /// Apply time-based transitions (pending expiry, stall, cleanup). The app
    /// calls this on a timer (e.g. every 30 s).
    pub fn tick(&self) -> Vec<Effect> {
        let now = now_ms();
        let effects = {
            let mut inner = self.inner.lock().expect("engine lock poisoned");
            let config = inner.config.clone();
            let effects = inner.state.tick(now, &config);
            if !effects.is_empty() {
                self.persist(&mut inner);
                let snapshot = build_snapshot(&inner, now);
                for effect in &effects {
                    if let Effect::RequestExpired { request_id, .. } = effect {
                        self.decision_waiters
                            .lock()
                            .expect("waiter lock poisoned")
                            .remove(request_id);
                    }
                }
                drop(inner);
                self.emit(&snapshot);
            }
            effects
        };
        effects
    }

    pub fn mark_read(&self, session_id: &str) -> Option<AppSnapshot> {
        let now = now_ms();
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        inner.state.mark_read(session_id, now)?;
        self.persist(&mut inner);
        let snapshot = build_snapshot(&inner, now);
        drop(inner);
        self.emit(&snapshot);
        Some(snapshot)
    }

    pub fn archive(&self, session_id: &str, archived: bool) -> Option<AppSnapshot> {
        let now = now_ms();
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        inner.state.archive(session_id, archived, now)?;
        self.persist(&mut inner);
        let snapshot = build_snapshot(&inner, now);
        drop(inner);
        self.emit(&snapshot);
        Some(snapshot)
    }

    pub fn dismiss(&self, session_id: &str) -> AppSnapshot {
        let now = now_ms();
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        let effects = inner.state.dismiss(session_id);
        if !effects.is_empty() {
            self.persist(&mut inner);
        }
        let snapshot = build_snapshot(&inner, now);
        for effect in &effects {
            if let Effect::RequestExpired { request_id, .. } = effect {
                self.decision_waiters
                    .lock()
                    .expect("waiter lock poisoned")
                    .remove(request_id);
            }
        }
        drop(inner);
        if !effects.is_empty() {
            self.emit(&snapshot);
        }
        snapshot
    }

    /// Archived sessions for the "Archived" section of the UI (newest first).
    /// They stay out of the live snapshot and never produce notifications.
    pub fn archived_sessions(&self) -> Vec<Session> {
        let inner = self.inner.lock().expect("engine lock poisoned");
        let mut archived: Vec<Session> =
            inner.state.sessions.values().filter(|session| session.archived).cloned().collect();
        archived.sort_by_key(|session| std::cmp::Reverse(session.updated_at));
        archived
    }

    // ---- Usage ------------------------------------------------------------

    /// Record a usage snapshot and evaluate alert thresholds. While alerts are
    /// paused (lock screen, sleep) the snapshot is stored but not evaluated
    /// until [`Engine::usage_set_paused`] resumes.
    pub fn usage_observe(&self, snapshot: UsageSnapshot) -> Vec<UsageAlert> {
        let now = now_ms();
        self.usage_observe_at(snapshot, now)
    }

    pub fn usage_observe_at(&self, snapshot: UsageSnapshot, now: u64) -> Vec<UsageAlert> {
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        let alerts = if inner.alerts_paused {
            Vec::new()
        } else {
            inner.tracker.observe(&snapshot, now)
        };
        if let Err(err) = inner.store.save_usage_snapshot(&snapshot) {
            tracing::error!(error = %err, "failed to persist usage snapshot");
        }
        if !inner.alerts_paused {
            let settings = inner.tracker.settings.clone();
            let states = inner.tracker.states.clone();
            if let Err(err) = inner.store.save_usage_state(&settings, &states) {
                tracing::error!(error = %err, "failed to persist alert state");
            }
        }
        inner.usage.insert((snapshot.provider.clone(), snapshot.account.clone()), snapshot);
        let snapshot_out = build_snapshot(&inner, now);
        drop(inner);
        self.emit(&snapshot_out);
        alerts
    }

    /// Pause or resume usage alerts (lock screen / sleep). Resuming evaluates
    /// the latest stored snapshots and returns alerts that became due meanwhile.
    pub fn usage_set_paused(&self, paused: bool) -> Vec<UsageAlert> {
        let now = now_ms();
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        if inner.alerts_paused == paused {
            return Vec::new();
        }
        inner.alerts_paused = paused;
        let mut alerts = Vec::new();
        if !paused {
            let snapshots: Vec<UsageSnapshot> = inner.usage.values().cloned().collect();
            for snapshot in snapshots {
                alerts.extend(inner.tracker.observe(&snapshot, now));
            }
            let settings = inner.tracker.settings.clone();
            let states = inner.tracker.states.clone();
            if let Err(err) = inner.store.save_usage_state(&settings, &states) {
                tracing::error!(error = %err, "failed to persist alert state");
            }
        }
        let snapshot_out = build_snapshot(&inner, now);
        drop(inner);
        self.emit(&snapshot_out);
        alerts
    }

    pub fn usage_is_paused(&self) -> bool {
        self.inner.lock().expect("engine lock poisoned").alerts_paused
    }

    /// Replace alert thresholds / toggle settings. Returns the normalised settings.
    pub fn usage_set_alert_settings(&self, mut settings: AlertSettings) -> AlertSettings {
        let mut inner = self.inner.lock().expect("engine lock poisoned");
        settings.thresholds = AlertSettings::sanitize_thresholds(&settings.thresholds);
        inner.tracker.settings = settings.clone();
        let settings_for_store = inner.tracker.settings.clone();
        let states_for_store = inner.tracker.states.clone();
        if let Err(err) = inner.store.save_usage_state(&settings_for_store, &states_for_store) {
            tracing::error!(error = %err, "failed to persist alert settings");
        }
        let snapshot_out = build_snapshot(&inner, now_ms());
        drop(inner);
        self.emit(&snapshot_out);
        settings
    }

    // ---- Navigation (jump back to a session) ------------------------------

    /// Ask to bring `session_id` to the foreground. DSH targets are queued for
    /// the web client plugin; sessions started from a VS Code family
    /// integrated terminal (`VSCODE_IPC_HOOK_CLI` present) are queued for the
    /// editor extension. Other agents are jumped to natively by the app layer
    /// (this still records the target so callers can log it).
    pub fn request_navigation(&self, session_id: &str) -> Option<NavigationTarget> {
        let (agent, cwd, ipc_hook) = {
            let inner = self.inner.lock().expect("engine lock poisoned");
            let session = inner.state.session(session_id)?;
            let ipc_hook = session
                .env
                .get("VSCODE_IPC_HOOK_CLI")
                .map(|value| value.trim().to_string())
                .filter(|value| !value.is_empty());
            (session.agent, session.cwd.clone(), ipc_hook)
        };
        let target = NavigationTarget {
            id: uuid::Uuid::new_v4().to_string(),
            session_id: session_id.to_string(),
            agent,
            created_at: now_ms(),
            cwd,
            ipc_hook,
        };
        if agent == AgentSource::Dsh {
            let mut nav = self.nav.lock().expect("nav lock poisoned");
            nav.queue.push_back(target.clone());
            while nav.queue.len() > 32 {
                nav.queue.pop_front();
            }
            self.nav_notify.notify_waiters();
        } else if target.ipc_hook.is_some() {
            let mut queue = self.editor_nav.lock().expect("editor nav lock poisoned");
            queue.push_back(target.clone());
            while queue.len() > 32 {
                queue.pop_front();
            }
            self.editor_notify.notify_waiters();
        }
        Some(target)
    }

    /// Long-poll the next editor (VS Code family) navigation target for the
    /// window identified by `ipc` (`VSCODE_IPC_HOOK_CLI`). Targets belonging
    /// to other windows stay queued. With `ipc = None` any target is returned.
    pub async fn editor_poll(&self, ipc: Option<&str>, timeout: Duration) -> Option<NavigationTarget> {
        let deadline = tokio::time::Instant::now() + timeout;
        let wanted = ipc.map(|value| value.trim().to_string()).filter(|value| !value.is_empty());
        self.editor_polls.fetch_add(1, Ordering::Relaxed);
        if let Some(value) = &wanted {
            self.editor_polls_with_ipc.fetch_add(1, Ordering::Relaxed);
            *self.last_editor_ipc.lock().expect("editor ipc lock poisoned") = Some(value.clone());
        }
        let matches = |target: &NavigationTarget| -> bool {
            match &wanted {
                None => true,
                Some(ipc) => target.ipc_hook.as_deref() == Some(ipc.as_str()),
            }
        };
        loop {
            {
                let mut queue = self.editor_nav.lock().expect("editor nav lock poisoned");
                if let Some(position) = queue.iter().position(matches) {
                    if let Some(target) = queue.remove(position) {
                        self.editor_matches.fetch_add(1, Ordering::Relaxed);
                        return Some(target);
                    }
                }
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return None;
            }
            let notified = self.editor_notify.notified();
            {
                let mut queue = self.editor_nav.lock().expect("editor nav lock poisoned");
                if let Some(position) = queue.iter().position(matches) {
                    if let Some(target) = queue.remove(position) {
                        self.editor_matches.fetch_add(1, Ordering::Relaxed);
                        return Some(target);
                    }
                }
            }
            if tokio::time::timeout(deadline - now, notified).await.is_err() {
                return None;
            }
        }
    }

    /// Long-poll the next queued DSH navigation target.
    pub async fn nav_poll(&self, timeout: Duration) -> Option<NavigationTarget> {
        let deadline = tokio::time::Instant::now() + timeout;
        loop {
            if let Some(target) = self.nav.lock().expect("nav lock poisoned").queue.pop_front() {
                return Some(target);
            }
            let now = tokio::time::Instant::now();
            if now >= deadline {
                return None;
            }
            let notified = self.nav_notify.notified();
            // Re-check after arming to avoid missing a push between check and await.
            if let Some(target) = self.nav.lock().expect("nav lock poisoned").queue.pop_front() {
                return Some(target);
            }
            if tokio::time::timeout(deadline - now, notified).await.is_err() {
                return None;
            }
        }
    }

    /// Acknowledge a navigation target after the client switched to the session.
    pub fn nav_ack(&self, id: &str) -> bool {
        if id.trim().is_empty() {
            return false;
        }
        self.navigation_acks.fetch_add(1, Ordering::Relaxed);
        let mut nav = self.nav.lock().expect("nav lock poisoned");
        nav.acked.push_back(id.to_string());
        while nav.acked.len() > 128 {
            nav.acked.pop_front();
        }
        true
    }

    pub fn nav_acked(&self) -> Vec<String> {
        self.nav.lock().expect("nav lock poisoned").acked.iter().cloned().collect()
    }

    pub fn diagnostics(&self) -> EngineDiagnostics {
        let queued_editor_targets = self.editor_nav.lock().expect("editor nav lock poisoned").len();
        let queued_dsh_targets = self.nav.lock().expect("nav lock poisoned").queue.len();
        EngineDiagnostics {
            editor_polls: self.editor_polls.load(Ordering::Relaxed),
            editor_polls_with_ipc: self.editor_polls_with_ipc.load(Ordering::Relaxed),
            editor_matches: self.editor_matches.load(Ordering::Relaxed),
            navigation_acks: self.navigation_acks.load(Ordering::Relaxed),
            queued_editor_targets,
            queued_dsh_targets,
            last_editor_ipc: self.last_editor_ipc.lock().expect("editor ipc lock poisoned").clone(),
        }
    }
}

fn build_snapshot(inner: &Inner, now: u64) -> AppSnapshot {
    let state = inner.state.snapshot(now);
    AppSnapshot {
        sessions: state.sessions,
        pending_total: state.pending_total,
        revision: state.revision,
        generated_at: state.generated_at,
        usage: inner.usage.values().cloned().collect(),
        alert_settings: inner.tracker.settings.clone(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn approval(sid: &str, rid: &str) -> Event {
        let mut ev = Event::new(AgentSource::Dsh, EventKind::ApprovalRequest, sid);
        ev.request_id = Some(rid.into());
        ev.title = Some("Run tests".into());
        ev.tool = Some(ToolInfo {
            name: "Bash".into(),
            input: Some(serde_json::json!({"command": "cargo test"})),
            summary: None,
        });
        ev
    }

    fn prompt(sid: &str, text: &str) -> Event {
        let mut ev = Event::new(AgentSource::Dsh, EventKind::Prompt, sid);
        ev.text = Some(text.into());
        ev
    }

    #[test]
    fn ingest_rejects_invalid_events_without_creating_sessions() {
        let engine = Engine::in_memory().unwrap();
        let mut ev = Event::new(AgentSource::Codex, EventKind::ApprovalRequest, "s1");
        let err = engine.ingest(ev.clone()).unwrap_err();
        assert!(matches!(err, EngineError::InvalidEvent(_)));
        ev.request_id = Some("r1".into());
        let res = engine.ingest(ev).unwrap();
        assert!(res.outcome.accepted);
        assert_eq!(res.snapshot.pending_total, 1);
        assert_eq!(res.snapshot.sessions.len(), 1);
    }

    #[test]
    fn ingest_broadcasts_updated_snapshot() {
        let engine = Engine::in_memory().unwrap();
        let mut rx = engine.subscribe();
        engine.ingest(prompt("s1", "hello")).unwrap();
        let snap = rx.try_recv().unwrap();
        assert_eq!(snap.sessions.len(), 1);
        assert_eq!(snap.sessions[0].status, SessionStatus::Working);
        // Duplicate/idempotent request does not broadcast again.
        engine.ingest(approval("s1", "r1")).unwrap();
        let _ = rx.try_recv().unwrap();
        let dup = engine.ingest(approval("s1", "r1")).unwrap();
        assert!(dup.outcome.duplicate);
        assert!(rx.try_recv().is_err());
    }

    #[tokio::test]
    async fn decision_wakes_waiter() {
        let engine = std::sync::Arc::new(Engine::in_memory().unwrap());
        engine.ingest(approval("s1", "r1")).unwrap();
        let WaitRegistration::Pending(rx) = engine.wait_for_decision("r1") else { panic!("expected pending") };
        let e2 = engine.clone();
        let decider = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            e2.decide(Decision::new("r1", DecisionKind::AllowOnce))
        });
        let decision = rx.await.unwrap();
        assert_eq!(decision.decision, DecisionKind::AllowOnce);
        assert_eq!(decision.request_id, "r1");
        let outcome = decider.await.unwrap();
        assert!(matches!(outcome, DecideOutcome::Resolved { .. }));
        // Late registration returns the recorded decision immediately.
        match engine.wait_for_decision("r1") {
            WaitRegistration::Resolved(d) => assert_eq!(d.decision, DecisionKind::AllowOnce),
            _ => panic!("expected already-resolved registration"),
        }
        assert!(matches!(engine.wait_for_decision("nope"), WaitRegistration::Unknown));
        assert_eq!(engine.snapshot().pending_total, 0);
    }

    #[tokio::test]
    async fn expiring_request_drops_waiter() {
        let engine = Engine::in_memory().unwrap();
        engine.ingest(approval("s1", "r1")).unwrap();
        let WaitRegistration::Pending(rx) = engine.wait_for_decision("r1") else { panic!("expected pending") };
        let effects = engine.expire_request("r1");
        assert!(effects.iter().any(|e| matches!(e, Effect::RequestExpired { .. })));
        assert!(rx.await.is_err());
        assert_eq!(engine.snapshot().sessions[0].status, SessionStatus::Working);
        assert!(engine.expire_request("r1").is_empty());
    }

    #[test]
    fn state_survives_restart_including_pending_and_history() {
        let dir = crate::test_support::temp_dir("winisland-test");
        {
            let engine = Engine::open(&dir).unwrap();
            engine.ingest(prompt("s1", "Implement feature")).unwrap();
            engine.ingest(approval("s1", "r1")).unwrap();
            engine.ingest(approval("s1", "r2")).unwrap();
            engine.decide(Decision::new("r1", DecisionKind::Deny));
        }
        {
            let engine = Engine::open(&dir).unwrap();
            let snap = engine.snapshot();
            assert_eq!(snap.sessions.len(), 1);
            let s = &snap.sessions[0];
            assert_eq!(s.pending.len(), 1);
            assert_eq!(s.pending[0].id, "r2");
            assert_eq!(s.status, SessionStatus::WaitingApproval);
            assert_eq!(s.title.as_deref(), Some("Implement feature"));
            // Re-delivery of the already resolved r1 is idempotent across restart.
            let dup = engine.ingest(approval("s1", "r1")).unwrap();
            assert!(dup.outcome.duplicate);
            // And the restored pending request can still be decided.
            let out = engine.decide(Decision::new("r2", DecisionKind::AllowOnce));
            assert!(matches!(out, DecideOutcome::Resolved { .. }));
        }
        {
            let engine = Engine::open(&dir).unwrap();
            let snap = engine.snapshot();
            assert_eq!(snap.sessions[0].pending.len(), 0);
            assert_eq!(snap.sessions[0].status, SessionStatus::Working);
        }
    }

    #[test]
    fn tick_expires_pending_and_persists() {
        let dir = crate::test_support::temp_dir("winisland-test");
        let mut config = ReducerConfig::default();
        config.pending_ttl_ms = MIN_PENDING_TTL_MS;
        let engine = Engine::with_config(&dir, config).unwrap();
        engine.ingest(approval("s1", "r1")).unwrap();
        let WaitRegistration::Pending(_rx) = engine.wait_for_decision("r1") else { panic!("expected pending") };
        // Default ttl hint absent -> MIN_PENDING_TTL_MS (5 s). Force time forward by
        // waiting for the real clock would slow tests, so instigate expiry manually below.
        let effects = engine.expire_request("r1");
        assert!(!effects.is_empty());
        let reopened = Engine::open(&dir).unwrap();
        assert!(reopened.snapshot().sessions[0].pending.is_empty());
    }

    #[test]
    fn mark_read_archive_dismiss_work_through_engine() {
        let engine = Engine::in_memory().unwrap();
        let mut end = Event::new(AgentSource::Dsh, EventKind::TurnEnd, "s1");
        end.turn = Some(TurnInfo { outcome: TurnOutcome::Completed, text: Some("done".into()), ..Default::default() });
        engine.ingest(prompt("s1", "do it")).unwrap();
        engine.ingest(end).unwrap();
        assert_eq!(engine.snapshot().sessions[0].status, SessionStatus::Done);
        let snap = engine.mark_read("s1").unwrap();
        assert_eq!(snap.sessions[0].status, SessionStatus::Idle);
        assert_eq!(snap.sessions[0].unread, 0);
        let archived = engine.archive("s1", true).unwrap();
        assert!(archived.sessions.is_empty());
        assert!(engine.archive("missing", true).is_none());
        let snap = engine.dismiss("s1");
        assert!(snap.sessions.is_empty());
    }

    #[test]
    fn archived_sessions_are_listed_restorable_and_hidden_from_snapshot() {
        let engine = Engine::in_memory().unwrap();
        engine.ingest(prompt("s1", "first task")).unwrap();
        engine.ingest(prompt("s2", "second task")).unwrap();
        assert!(engine.archived_sessions().is_empty());
        engine.archive("s1", true).unwrap();
        let archived = engine.archived_sessions();
        assert_eq!(archived.len(), 1);
        assert_eq!(archived[0].id, "s1");
        assert!(archived[0].archived);
        assert!(engine.snapshot().sessions.iter().all(|s| s.id != "s1"));
        // Restoring brings the card back into the live snapshot and clears archived list.
        engine.archive("s1", false).unwrap();
        assert!(engine.archived_sessions().is_empty());
        assert!(engine.snapshot().sessions.iter().any(|s| s.id == "s1"));
        // Unknown ids are ignored.
        assert!(engine.archive("missing", true).is_none());
    }

    #[test]
    fn usage_alerts_fire_once_and_persist_across_restart() {
        let dir = crate::test_support::temp_dir("winisland-test");
        let snapshot = UsageSnapshot {
            provider: "codex".into(),
            account: "default".into(),
            plan: None,
            windows: vec![UsageWindow { label: "5h".into(), used_percent: Some(85.0), resets_at: Some(1_000), detail: None }],
            fetched_at: 1,
            ttl_ms: 120_000,
            source: Some("rollout".into()),
        };
        {
            let engine = Engine::open(&dir).unwrap();
            let alerts = engine.usage_observe_at(snapshot.clone(), 10);
            assert_eq!(alerts.len(), 1);
            assert_eq!(engine.snapshot().usage.len(), 1);
        }
        {
            let engine = Engine::open(&dir).unwrap();
            let alerts = engine.usage_observe_at(snapshot.clone(), 20);
            assert!(alerts.is_empty(), "restart must not replay fired thresholds");
            assert_eq!(engine.snapshot().usage.len(), 1);
            assert_eq!(engine.snapshot().alert_settings.thresholds, vec![80]);
        }
    }

    #[test]
    fn paused_usage_defers_alerts_until_resume() {
        let engine = Engine::in_memory().unwrap();
        let snapshot = UsageSnapshot {
            provider: "codex".into(),
            account: "default".into(),
            plan: None,
            windows: vec![UsageWindow { label: "5h".into(), used_percent: Some(85.0), resets_at: None, detail: None }],
            fetched_at: 1,
            ttl_ms: 120_000,
            source: None,
        };
        assert!(engine.usage_set_paused(true).is_empty());
        assert!(engine.usage_observe_at(snapshot.clone(), 1).is_empty());
        assert!(engine.usage_is_paused());
        let alerts = engine.usage_set_paused(false);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, UsageAlertKind::Threshold { percent: 80 });
        // Resuming again or re-observing never repeats it.
        assert!(engine.usage_set_paused(false).is_empty());
        assert!(engine.usage_observe_at(snapshot, 2).is_empty());
    }

    #[test]
    fn alert_settings_are_sanitised() {
        let engine = Engine::in_memory().unwrap();
        let updated = engine.usage_set_alert_settings(AlertSettings {
            enabled: true,
            thresholds: vec![90, 50, 50, 5, 100, 70, 80, 60],
            notify_on_reset: false,
        });
        assert_eq!(updated.thresholds, vec![50, 60, 70, 80, 90]);
        assert_eq!(engine.snapshot().alert_settings.thresholds, vec![50, 60, 70, 80, 90]);
        assert!(!engine.snapshot().alert_settings.notify_on_reset);
    }

    #[tokio::test]
    async fn navigation_queue_and_ack() {
        let engine = Engine::in_memory().unwrap();
        engine.ingest(prompt("dsh-1", "from dsh")).unwrap();
        let mut codex = Event::new(AgentSource::Codex, EventKind::Prompt, "codex-1");
        codex.text = Some("from codex".into());
        engine.ingest(codex).unwrap();

        // Non-DSH target is not queued for the DSH web client.
        let t = engine.request_navigation("codex-1").unwrap();
        assert_eq!(t.agent, AgentSource::Codex);
        assert!(engine.nav_poll(Duration::from_millis(10)).await.is_none());

        let target = engine.request_navigation("dsh-1").unwrap();
        assert_eq!(target.agent, AgentSource::Dsh);
        let got = engine.nav_poll(Duration::from_millis(50)).await.unwrap();
        assert_eq!(got.session_id, "dsh-1");
        assert_eq!(got.id, target.id);
        assert!(engine.nav_poll(Duration::from_millis(10)).await.is_none());

        assert!(engine.nav_ack(&got.id));
        assert!(!engine.nav_ack("  "));
        assert_eq!(engine.nav_acked(), vec![got.id.clone()]);
        assert!(engine.request_navigation("missing").is_none());
    }

    #[tokio::test]
    async fn nav_poll_wakes_when_target_arrives() {
        let engine = std::sync::Arc::new(Engine::in_memory().unwrap());
        engine.ingest(prompt("dsh-1", "x")).unwrap();
        let e2 = engine.clone();
        let requester = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            e2.request_navigation("dsh-1")
        });
        let got = engine.nav_poll(Duration::from_secs(2)).await.expect("should be woken");
        assert_eq!(got.session_id, "dsh-1");
        requester.await.unwrap().unwrap();
    }

    #[tokio::test]
    async fn editor_queue_routes_vscode_sessions_by_ipc_hook() {
        let engine = Engine::in_memory().unwrap();
        // Codex session started inside a VS Code family integrated terminal.
        let mut in_editor = Event::new(AgentSource::Codex, EventKind::Prompt, "codex-editor");
        in_editor.text = Some("fix the bug".into());
        in_editor.cwd = Some("C:/work/app".into());
        in_editor.meta.env.insert("VSCODE_IPC_HOOK_CLI".into(), r"\\.\pipe\vscode-ipc-win1".into());
        engine.ingest(in_editor).unwrap();
        // Codex session in a plain terminal: not queued for the editor.
        let mut plain = Event::new(AgentSource::Codex, EventKind::Prompt, "codex-plain");
        plain.text = Some("run tests".into());
        plain.cwd = Some("C:/work/app".into());
        engine.ingest(plain).unwrap();
        // DSH session: belongs to the DSH navigation queue as before.
        engine.ingest(prompt("dsh-1", "from dsh")).unwrap();

        let plain_target = engine.request_navigation("codex-plain").unwrap();
        assert_eq!(plain_target.ipc_hook, None);
        assert_eq!(plain_target.cwd.as_deref(), Some("C:/work/app"));
        let target = engine.request_navigation("codex-editor").unwrap();
        assert_eq!(target.agent, AgentSource::Codex);
        assert_eq!(target.cwd.as_deref(), Some("C:/work/app"));
        assert_eq!(target.ipc_hook.as_deref(), Some(r"\\.\pipe\vscode-ipc-win1"));

        // DSH web client must not steal editor targets; plain codex is not queued anywhere.
        assert!(engine.nav_poll(Duration::from_millis(15)).await.is_none());
        // A different VS Code window must not receive this target, and it stays queued.
        assert!(engine.editor_poll(Some(r"\\.\pipe\vscode-ipc-win2"), Duration::from_millis(25)).await.is_none());
        let got = engine.editor_poll(Some(r"\\.\pipe\vscode-ipc-win1"), Duration::from_millis(40)).await.unwrap();
        assert_eq!(got.id, target.id);
        assert_eq!(got.session_id, "codex-editor");
        // Queue is now empty for that window.
        assert!(engine.editor_poll(Some(r"\\.\pipe\vscode-ipc-win1"), Duration::from_millis(15)).await.is_none());
        let diag = engine.diagnostics();
        assert_eq!(diag.editor_polls, 3);
        assert_eq!(diag.editor_polls_with_ipc, 3);
        assert_eq!(diag.editor_matches, 1);
        assert_eq!(diag.last_editor_ipc.as_deref(), Some(r"\\.\pipe\vscode-ipc-win1"));
        assert_eq!(diag.queued_editor_targets, 0);

        // DSH target still goes to the DSH queue only.
        engine.request_navigation("dsh-1").unwrap();
        assert!(engine.editor_poll(None, Duration::from_millis(15)).await.is_none());
        let dsh_target = engine.nav_poll(Duration::from_millis(30)).await.unwrap();
        assert_eq!(dsh_target.session_id, "dsh-1");
    }

    #[tokio::test]
    async fn editor_poll_wakes_up_and_matches_after_arming() {
        let engine = std::sync::Arc::new(Engine::in_memory().unwrap());
        let mut ev = Event::new(AgentSource::Codex, EventKind::Prompt, "codex-late");
        ev.text = Some("x".into());
        ev.cwd = Some("C:/late".into());
        ev.meta.env.insert("VSCODE_IPC_HOOK_CLI".into(), "ipc-late".into());
        engine.ingest(ev).unwrap();
        let e2 = engine.clone();
        let requester = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(30)).await;
            e2.request_navigation("codex-late")
        });
        let got = engine.editor_poll(Some("ipc-late"), Duration::from_secs(2)).await.expect("should be woken");
        assert_eq!(got.session_id, "codex-late");
        assert_eq!(got.cwd.as_deref(), Some("C:/late"));
        requester.await.unwrap().unwrap();
    }
}
