//! The single source of truth for session state.
//!
//! Every adapter normalises its events into [`crate::protocol::Event`]; the
//! reducer below is a pure, deterministic state transition function that is
//! thoroughly unit-tested. Time-dependent behaviour (pending expiry, stall
//! fallback, idle cleanup) lives in [`SessionState::tick`] so it can be tested
//! without sleeping.

use crate::protocol::*;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Idle sessions are cleaned up after 2 hours by default (configurable 30 min – 24 h / off).
pub const DEFAULT_IDLE_CLEANUP_MS: u64 = 2 * 60 * 60 * 1000;
/// A `working` session with no events for 4 hours falls back to `idle`.
pub const DEFAULT_WORKING_STALL_MS: u64 = 4 * 60 * 60 * 1000;
/// Default lifetime of a pending approval/question/plan request.
pub const DEFAULT_PENDING_TTL_MS: u64 = 60 * 60 * 1000;
pub const MIN_PENDING_TTL_MS: u64 = 5_000;
pub const MAX_PENDING_TTL_MS: u64 = 24 * 60 * 60 * 1000;
/// Upper bound of remembered resolved requests (used for idempotent re-delivery).
pub const RESOLVED_HISTORY_LIMIT: usize = 512;
/// Sanity cap for queued requests within one session.
pub const MAX_PENDING_PER_SESSION: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionStatus {
    Idle,
    Working,
    WaitingApproval,
    WaitingQuestion,
    WaitingPlan,
    Done,
    Error,
    Interrupted,
}

impl SessionStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            SessionStatus::Idle => "idle",
            SessionStatus::Working => "working",
            SessionStatus::WaitingApproval => "waiting_approval",
            SessionStatus::WaitingQuestion => "waiting_question",
            SessionStatus::WaitingPlan => "waiting_plan",
            SessionStatus::Done => "done",
            SessionStatus::Error => "error",
            SessionStatus::Interrupted => "interrupted",
        }
    }

    pub fn is_waiting(self) -> bool {
        matches!(
            self,
            SessionStatus::WaitingApproval | SessionStatus::WaitingQuestion | SessionStatus::WaitingPlan
        )
    }

    /// Card priority: waiting requests > error > working > done > interrupted > idle.
    pub fn priority(self) -> u8 {
        match self {
            SessionStatus::WaitingApproval | SessionStatus::WaitingQuestion | SessionStatus::WaitingPlan => 0,
            SessionStatus::Error => 1,
            SessionStatus::Working => 2,
            SessionStatus::Done => 3,
            SessionStatus::Interrupted => 4,
            SessionStatus::Idle => 5,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PendingKind {
    Approval,
    Question,
    Plan,
}

impl PendingKind {
    pub fn status(self) -> SessionStatus {
        match self {
            PendingKind::Approval => SessionStatus::WaitingApproval,
            PendingKind::Question => SessionStatus::WaitingQuestion,
            PendingKind::Plan => SessionStatus::WaitingPlan,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            PendingKind::Approval => "approval",
            PendingKind::Question => "question",
            PendingKind::Plan => "plan",
        }
    }

    /// Notification/sound category for the event that opened the request.
    pub fn event_kind(self) -> EventKind {
        match self {
            PendingKind::Approval => EventKind::ApprovalRequest,
            PendingKind::Question => EventKind::Question,
            PendingKind::Plan => EventKind::Plan,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PendingRequest {
    pub id: String,
    pub kind: PendingKind,
    pub created_at: u64,
    pub expires_at: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<QuestionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<PlanInfo>,
    /// The tool invocation the request refers to (approval cards mainly).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolInfo>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ResolvedRecord {
    pub request_id: String,
    pub session_id: String,
    pub kind: PendingKind,
    pub decision: DecisionKind,
    #[serde(default)]
    pub answers: Vec<Answer>,
    #[serde(default)]
    pub reason: Option<String>,
    pub resolved_at: u64,
}

impl ResolvedRecord {
    /// Rebuild the decision that resolved this request (used for idempotent re-delivery).
    pub fn to_decision(&self) -> Decision {
        Decision {
            v: PROTOCOL_VERSION,
            typ: default_decision_type(),
            request_id: self.request_id.clone(),
            decision: self.decision,
            answers: self.answers.clone(),
            reason: self.reason.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub agent: AgentSource,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    /// Display project name derived from the cwd (or meta.repo).
    #[serde(default)]
    pub project: Option<String>,
    #[serde(default)]
    pub repo: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub effort: Option<String>,
    #[serde(default)]
    pub speed_tps: Option<f64>,
    #[serde(default)]
    pub agent_version: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub terminal: Option<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    pub status: SessionStatus,
    #[serde(default)]
    pub unread: u32,
    #[serde(default)]
    pub archived: bool,
    pub started_at: u64,
    pub updated_at: u64,
    pub last_event_at: u64,
    #[serde(default)]
    pub ended: bool,
    #[serde(default)]
    pub ended_at: Option<u64>,
    #[serde(default)]
    pub turn_id: Option<String>,
    #[serde(default)]
    pub last_prompt: Option<String>,
    #[serde(default)]
    pub last_result: Option<String>,
    #[serde(default)]
    pub last_error: Option<String>,
    #[serde(default)]
    pub current_tool: Option<ToolInfo>,
    #[serde(default)]
    pub current_step: Option<String>,
    #[serde(default)]
    pub last_tool_name: Option<String>,
    #[serde(default)]
    pub subagent_count: u32,
    #[serde(default)]
    pub pending: Vec<PendingRequest>,
    #[serde(default)]
    pub title_is_explicit: bool,
    /// Incremented on every state change for this session.
    #[serde(default)]
    pub revision: u64,
}

impl Session {
    fn new(ev: &Event, now: u64) -> Self {
        let mut session = Self {
            id: ev.session_id.clone(),
            agent: ev.source,
            title: None,
            cwd: None,
            project: None,
            repo: None,
            branch: None,
            model: None,
            effort: None,
            speed_tps: None,
            agent_version: None,
            pid: None,
            terminal: None,
            env: BTreeMap::new(),
            status: SessionStatus::Idle,
            unread: 0,
            archived: false,
            started_at: now,
            updated_at: now,
            last_event_at: now,
            ended: false,
            ended_at: None,
            turn_id: None,
            last_prompt: None,
            last_result: None,
            last_error: None,
            current_tool: None,
            current_step: None,
            last_tool_name: None,
            subagent_count: 0,
            pending: Vec::new(),
            title_is_explicit: false,
            revision: 0,
        };
        session.merge_event_context(ev);
        session
    }

    pub fn current_pending(&self) -> Option<&PendingRequest> {
        self.pending.first()
    }

    fn merge_event_context(&mut self, ev: &Event) {
        if let Some(cwd) = nonempty(&ev.cwd) {
            if self.cwd.as_deref() != Some(cwd.as_str()) {
                self.project = project_from_cwd(&cwd);
                self.cwd = Some(cwd);
            }
        }
        // `title` on session_start / prompt is the real session title. On
        // approval/question/plan events the same field describes the card or
        // step, so it must never rename the session card.
        if matches!(ev.kind, EventKind::SessionStart | EventKind::Prompt) {
            if let Some(title) = nonempty(&ev.title) {
                if self.title.as_deref() != Some(title.as_str()) {
                    self.title = Some(title);
                    self.title_is_explicit = true;
                }
            }
        }
        let meta = &ev.meta;
        if let Some(v) = &meta.model {
            if !v.trim().is_empty() {
                self.model = Some(v.clone());
            }
        }
        if let Some(v) = &meta.effort {
            if !v.trim().is_empty() {
                self.effort = Some(v.clone());
            }
        }
        if let Some(v) = meta.speed_tps {
            if v.is_finite() && v >= 0.0 {
                self.speed_tps = Some(v);
            }
        }
        if let Some(v) = meta.pid {
            self.pid = Some(v);
        }
        if let Some(v) = &meta.terminal {
            if !v.trim().is_empty() {
                self.terminal = Some(v.clone());
            }
        }
        if let Some(v) = &meta.agent_version {
            self.agent_version = Some(v.clone());
        }
        if let Some(v) = &meta.branch {
            self.branch = Some(v.clone());
        }
        if let Some(v) = &meta.repo {
            if !v.trim().is_empty() {
                self.repo = Some(v.clone());
                if self.project.is_none() {
                    self.project = Some(v.clone());
                }
            }
        }
        if let Some(v) = meta.subagent_count {
            self.subagent_count = v;
        }
        for (k, v) in &meta.env {
            self.env.insert(k.clone(), v.clone());
        }
    }
}

/// Default `#[serde(rename)]` helper for the decision envelope type field.
fn default_decision_type() -> String {
    "decision".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ReducerConfig {
    /// `None` disables idle cleanup entirely.
    pub idle_cleanup_ms: Option<u64>,
    pub working_stall_ms: u64,
    pub pending_ttl_ms: u64,
}

impl Default for ReducerConfig {
    fn default() -> Self {
        Self {
            idle_cleanup_ms: Some(DEFAULT_IDLE_CLEANUP_MS),
            working_stall_ms: DEFAULT_WORKING_STALL_MS,
            pending_ttl_ms: DEFAULT_PENDING_TTL_MS,
        }
    }
}

/// Side effects the engine turns into persistence, notifications and sound.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Effect {
    SessionChanged { session_id: String },
    SessionRemoved { session_id: String },
    StatusChanged { session_id: String, from: SessionStatus, to: SessionStatus },
    RequestOpened { session_id: String, request_id: String, kind: PendingKind },
    RequestResolved { session_id: String, request_id: String, kind: PendingKind, decision: DecisionKind },
    RequestExpired { session_id: String, request_id: String, kind: PendingKind },
    TurnFinished { session_id: String, outcome: TurnOutcome },
    ErrorOccurred { session_id: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct ApplyOutcome {
    pub accepted: bool,
    pub duplicate: bool,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl ApplyOutcome {
    fn rejected(error: impl Into<String>) -> Self {
        Self { accepted: false, duplicate: false, effects: Vec::new(), request_id: None, error: Some(error.into()) }
    }

    fn duplicate(request_id: Option<String>) -> Self {
        Self { accepted: true, duplicate: true, effects: Vec::new(), request_id, error: None }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum DecideOutcome {
    Resolved { session_id: String, decision: Decision, effects: Vec<Effect> },
    Duplicate { session_id: String, record: ResolvedRecord },
    NotFound,
    Invalid { session_id: String, reason: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct StateSnapshot {
    pub sessions: Vec<Session>,
    pub pending_total: usize,
    pub revision: u64,
    pub generated_at: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct SessionState {
    #[serde(default)]
    pub sessions: BTreeMap<String, Session>,
    #[serde(default)]
    pub resolved: BTreeMap<String, ResolvedRecord>,
    #[serde(default)]
    pub revision: u64,
}

impl SessionState {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn session(&self, id: &str) -> Option<&Session> {
        self.sessions.get(id)
    }

    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.sessions.values()
    }

    /// Apply one normalised event. Deterministic for a given `(state, event, now, config)`.
    pub fn apply(&mut self, ev: &Event, now: u64, cfg: &ReducerConfig) -> ApplyOutcome {
        if let Err(err) = ev.validate() {
            return ApplyOutcome::rejected(err.to_string());
        }
        if ev.kind == EventKind::Unknown {
            // Forward compatibility: ignore event kinds we do not understand yet.
            return ApplyOutcome::duplicate(None);
        }

        // ---- Idempotency gate for blocking requests --------------------------
        if ev.kind.is_request() {
            let rid = ev.request_id.clone().unwrap_or_default();
            if let Some(rec) = self.resolved.get(&rid) {
                let _ = rec;
                return ApplyOutcome::duplicate(Some(rid));
            }
            if self.sessions.values().any(|s| s.pending.iter().any(|p| p.id == rid)) {
                return ApplyOutcome::duplicate(Some(rid));
            }
        }

        let mut effects: Vec<Effect> = Vec::new();
        let mut request_id_out: Option<String> = None;

        let session = if let Some(existing) = self.sessions.get_mut(&ev.session_id) {
            existing
        } else {
            let fresh = Session::new(ev, now);
            self.sessions.insert(ev.session_id.clone(), fresh);
            self.sessions.get_mut(&ev.session_id).expect("just inserted")
        };
        let from_status = session.status;
        session.merge_event_context(ev);
        if let Some(turn_id) = nonempty(&ev.turn_id) {
            session.turn_id = Some(turn_id);
        }

        match ev.kind {
            EventKind::SessionStart => {
                session.ended = false;
                session.ended_at = None;
                if matches!(
                    session.status,
                    SessionStatus::Idle
                        | SessionStatus::Done
                        | SessionStatus::Error
                        | SessionStatus::Interrupted
                ) {
                    session.status = SessionStatus::Idle;
                }
            }
            EventKind::Prompt => {
                session.status = SessionStatus::Working;
                session.ended = false;
                session.ended_at = None;
                session.unread = 0;
                session.last_error = None;
                session.current_tool = None;
                session.current_step = None;
                if let Some(text) = nonempty(&ev.text) {
                    session.last_prompt = Some(text.clone());
                    if session.title.is_none() {
                        session.title = Some(derive_title(&text));
                    }
                }
            }
            EventKind::ToolStart => {
                if let Some(tool) = &ev.tool {
                    session.last_tool_name = Some(tool.name.clone());
                    session.current_step = Some(tool.summary_or_name());
                    session.current_tool = Some(tool.clone());
                } else if let Some(text) = nonempty(&ev.text) {
                    session.current_step = Some(truncate_chars(&text, 160));
                }
                if session.pending.is_empty() && !session.ended {
                    session.status = SessionStatus::Working;
                }
            }
            EventKind::ToolEnd => {
                session.current_tool = None;
                session.current_step = None;
                if session.pending.is_empty() && !session.ended {
                    session.status = SessionStatus::Working;
                }
            }
            EventKind::ApprovalRequest | EventKind::Question | EventKind::Plan => {
                let rid = ev.request_id.clone().unwrap_or_default();
                if session.pending.len() >= MAX_PENDING_PER_SESSION {
                    return ApplyOutcome::rejected("too many pending requests for this session");
                }
                let kind = match ev.kind {
                    EventKind::ApprovalRequest => PendingKind::Approval,
                    EventKind::Question => PendingKind::Question,
                    _ => PendingKind::Plan,
                };
                let ttl = ev
                    .meta
                    .ttl_ms
                    .unwrap_or(cfg.pending_ttl_ms)
                    .clamp(MIN_PENDING_TTL_MS, MAX_PENDING_TTL_MS);
                let (approval, question, plan) = match kind {
                    PendingKind::Approval => (Some(build_approval(ev)), None, None),
                    PendingKind::Question => (None, Some(build_question(ev)), None),
                    PendingKind::Plan => {
                        let body = ev.text.clone().unwrap_or_default();
                        (
                            None,
                            None,
                            Some(PlanInfo {
                                title: ev.title.clone(),
                                body,
                                allow_feedback: true,
                            }),
                        )
                    }
                };
                let pending = PendingRequest {
                    id: rid.clone(),
                    kind,
                    created_at: now,
                    expires_at: now.saturating_add(ttl),
                    approval,
                    question,
                    plan,
                    tool: ev.tool.clone(),
                };
                session.pending.push(pending);
                session.status = session.pending[0].kind.status();
                effects.push(Effect::RequestOpened {
                    session_id: session.id.clone(),
                    request_id: rid.clone(),
                    kind,
                });
                request_id_out = Some(rid);
            }
            EventKind::TurnEnd => {
                let turn = ev.turn.clone().unwrap_or_default();
                let outcome = turn.outcome;
                session.current_tool = None;
                session.current_step = None;
                drain_pending(session, &mut effects);
                match outcome {
                    TurnOutcome::Interrupted => {
                        session.status = SessionStatus::Interrupted;
                        session.last_result = turn.text.or_else(|| ev.text.clone());
                        session.last_error = None;
                    }
                    TurnOutcome::Error => {
                        session.status = SessionStatus::Error;
                        session.last_error = turn
                            .error
                            .or_else(|| ev.text.clone())
                            .filter(|s| !s.trim().is_empty())
                            .or_else(|| Some("Unknown error".to_string()));
                        session.last_result = turn.text;
                        session.unread = session.unread.saturating_add(1);
                        effects.push(Effect::ErrorOccurred { session_id: session.id.clone() });
                    }
                    // `Unknown` is treated like a normal completion for forward compatibility.
                    TurnOutcome::Completed | TurnOutcome::Unknown => {
                        session.status = SessionStatus::Done;
                        session.last_error = None;
                        session.last_result = turn.text.or_else(|| ev.text.clone());
                        session.unread = session.unread.saturating_add(1);
                    }
                }
                session.ended = false;
                effects.push(Effect::TurnFinished { session_id: session.id.clone(), outcome });
            }
            EventKind::Error => {
                drain_pending(session, &mut effects);
                session.status = SessionStatus::Error;
                session.current_tool = None;
                session.current_step = None;
                session.last_error = Some(
                    ev.text
                        .clone()
                        .filter(|s| !s.trim().is_empty())
                        .unwrap_or_else(|| "Unknown error".to_string()),
                );
                session.unread = session.unread.saturating_add(1);
                effects.push(Effect::ErrorOccurred { session_id: session.id.clone() });
            }
            EventKind::SessionEnd => {
                drain_pending(session, &mut effects);
                session.ended = true;
                session.ended_at = Some(now);
                session.current_tool = None;
                session.current_step = None;
                if matches!(session.status, SessionStatus::Working) || session.status.is_waiting() {
                    session.status = SessionStatus::Interrupted;
                }
            }
            EventKind::Unknown => unreachable!("handled above"),
        }

        session.updated_at = now;
        session.last_event_at = now;
        session.revision = session.revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);

        if session.status != from_status {
            effects.insert(
                0,
                Effect::StatusChanged {
                    session_id: session.id.clone(),
                    from: from_status,
                    to: session.status,
                },
            );
        }
        effects.push(Effect::SessionChanged { session_id: session.id.clone() });

        ApplyOutcome { accepted: true, duplicate: false, effects, request_id: request_id_out, error: None }
    }

    /// Resolve a pending request with a user decision.
    pub fn decide(&mut self, decision: &Decision, now: u64) -> DecideOutcome {
        if let Err(err) = decision.validate() {
            return DecideOutcome::Invalid { session_id: String::new(), reason: err.to_string() };
        }
        let rid = decision.request_id.clone();
        let location = self
            .sessions
            .values()
            .find(|s| s.pending.iter().any(|p| p.id == rid))
            .map(|s| s.id.clone());
        let Some(session_id) = location else {
            return match self.resolved.get(&rid) {
                Some(record) => DecideOutcome::Duplicate { session_id: record.session_id.clone(), record: record.clone() },
                None => DecideOutcome::NotFound,
            };
        };

        let mut effects: Vec<Effect> = Vec::new();
        let record_kind: PendingKind;
        {
            let session = self.sessions.get_mut(&session_id).expect("located above");
            let Some(idx) = session.pending.iter().position(|p| p.id == rid) else {
                return DecideOutcome::NotFound;
            };
            let pending = &session.pending[idx];
            let kind = pending.kind;
            record_kind = kind;
            if let Err(reason) = validate_decision(pending, decision) {
                return DecideOutcome::Invalid { session_id, reason };
            }
            let from_status = session.status;
            session.pending.remove(idx);
            if let Some(next) = session.pending.first() {
                session.status = next.kind.status();
            } else if session.ended {
                session.status = SessionStatus::Interrupted;
            } else {
                // The agent resumes (or the native client takes over).
                session.status = SessionStatus::Working;
            }
            session.updated_at = now;
            session.revision = session.revision.wrapping_add(1);
            if session.status != from_status {
                effects.push(Effect::StatusChanged {
                    session_id: session_id.clone(),
                    from: from_status,
                    to: session.status,
                });
            }
            effects.push(Effect::RequestResolved {
                session_id: session_id.clone(),
                request_id: rid.clone(),
                kind,
                decision: decision.decision,
            });
            effects.push(Effect::SessionChanged { session_id: session_id.clone() });
        }
        self.revision = self.revision.wrapping_add(1);
        self.resolved.insert(
            rid.clone(),
            ResolvedRecord {
                request_id: rid.clone(),
                session_id: session_id.clone(),
                kind: record_kind,
                decision: decision.decision,
                answers: decision.answers.clone(),
                reason: decision.reason.clone(),
                resolved_at: now,
            },
        );
        prune_resolved(&mut self.resolved);
        DecideOutcome::Resolved { session_id, decision: decision.clone(), effects }
    }

    /// Mark a session as read (clears unread and turns terminal states back to idle).
    pub fn mark_read(&mut self, session_id: &str, now: u64) -> Option<Vec<Effect>> {
        let session = self.sessions.get_mut(session_id)?;
        let from = session.status;
        session.unread = 0;
        if matches!(
            session.status,
            SessionStatus::Done | SessionStatus::Error | SessionStatus::Interrupted
        ) {
            session.status = SessionStatus::Idle;
        }
        session.updated_at = now;
        session.revision = session.revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        let mut effects = Vec::new();
        if session.status != from {
            effects.push(Effect::StatusChanged { session_id: session_id.to_string(), from, to: session.status });
        }
        effects.push(Effect::SessionChanged { session_id: session_id.to_string() });
        Some(effects)
    }

    /// Archive or restore a session card.
    pub fn archive(&mut self, session_id: &str, archived: bool, now: u64) -> Option<Vec<Effect>> {
        let session = self.sessions.get_mut(session_id)?;
        session.archived = archived;
        session.updated_at = now;
        session.revision = session.revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        Some(vec![Effect::SessionChanged { session_id: session_id.to_string() }])
    }

    /// Remove a session card immediately. Any pending request is expired first.
    pub fn dismiss(&mut self, session_id: &str) -> Vec<Effect> {
        let mut effects = Vec::new();
        if let Some(session) = self.sessions.remove(session_id) {
            for pending in session.pending {
                effects.push(Effect::RequestExpired {
                    session_id: session_id.to_string(),
                    request_id: pending.id,
                    kind: pending.kind,
                });
            }
            self.revision = self.revision.wrapping_add(1);
            effects.push(Effect::SessionRemoved { session_id: session_id.to_string() });
        }
        effects
    }

    /// Drop a single pending request without recording a decision (helper
    /// disconnected, request cancelled upstream, ...). The session goes back
    /// to working, or to the next queued request if there is one.
    pub fn expire_request(&mut self, request_id: &str, now: u64) -> Vec<Effect> {
        let mut effects = Vec::new();
        let Some(session_id) = self
            .sessions
            .values()
            .find(|s| s.pending.iter().any(|p| p.id == request_id))
            .map(|s| s.id.clone())
        else {
            return effects;
        };
        let Some(session) = self.sessions.get_mut(&session_id) else { return effects };
        let Some(index) = session.pending.iter().position(|p| p.id == request_id) else { return effects };
        let pending = session.pending.remove(index);
        effects.push(Effect::RequestExpired {
            session_id: session_id.clone(),
            request_id: pending.id,
            kind: pending.kind,
        });
        let from = session.status;
        if session.status.is_waiting() {
            session.status = match session.pending.first() {
                Some(next) => next.kind.status(),
                None if session.ended => SessionStatus::Interrupted,
                None => SessionStatus::Working,
            };
        }
        session.updated_at = now;
        session.revision = session.revision.wrapping_add(1);
        self.revision = self.revision.wrapping_add(1);
        if from != session.status {
            effects.insert(0, Effect::StatusChanged { session_id: session_id.clone(), from, to: session.status });
        }
        effects.push(Effect::SessionChanged { session_id });
        effects
    }

    /// Advance time-based state: pending expiry, working stall and idle cleanup.
    pub fn tick(&mut self, now: u64, cfg: &ReducerConfig) -> Vec<Effect> {
        let mut effects = Vec::new();
        let mut changed_sessions: Vec<String> = Vec::new();
        let mut removed: Vec<String> = Vec::new();
        for (id, session) in self.sessions.iter_mut() {
            let mut changed = false;
            if session.pending.iter().any(|p| p.expires_at <= now) {
                let expired: Vec<PendingRequest> =
                    session.pending.iter().filter(|p| p.expires_at <= now).cloned().collect();
                session.pending.retain(|p| p.expires_at > now);
                for p in expired {
                    effects.push(Effect::RequestExpired {
                        session_id: id.clone(),
                        request_id: p.id,
                        kind: p.kind,
                    });
                }
                changed = true;
            }
            if changed && session.status.is_waiting() {
                session.status = match session.pending.first() {
                    Some(next) => next.kind.status(),
                    None if session.ended => SessionStatus::Interrupted,
                    // The helper timed out or fell back to the native client; the agent
                    // keeps going. A later turn_end / stall will settle the final state.
                    None => SessionStatus::Working,
                };
            }
            if session.status == SessionStatus::Working
                && now.saturating_sub(session.last_event_at) >= cfg.working_stall_ms
            {
                session.status = SessionStatus::Idle;
                session.current_tool = None;
                session.current_step = None;
                changed = true;
            }
            if changed {
                session.updated_at = now;
                session.revision = session.revision.wrapping_add(1);
                changed_sessions.push(id.clone());
            }
            if let Some(ttl) = cfg.idle_cleanup_ms {
                let settled = matches!(
                    session.status,
                    SessionStatus::Idle
                        | SessionStatus::Done
                        | SessionStatus::Error
                        | SessionStatus::Interrupted
                );
                if settled && session.pending.is_empty() && now.saturating_sub(session.updated_at) >= ttl {
                    removed.push(id.clone());
                }
            }
        }
        for id in changed_sessions {
            self.revision = self.revision.wrapping_add(1);
            effects.push(Effect::SessionChanged { session_id: id });
        }
        for id in removed {
            self.sessions.remove(&id);
            self.revision = self.revision.wrapping_add(1);
            effects.push(Effect::SessionRemoved { session_id: id });
        }
        effects
    }

    /// Ordered, UI-ready view of the currently visible sessions.
    pub fn snapshot(&self, now: u64) -> StateSnapshot {
        let mut sessions: Vec<Session> = self.sessions.values().filter(|s| !s.archived).cloned().collect();
        sessions.sort_by(|a, b| {
            a.status
                .priority()
                .cmp(&b.status.priority())
                .then_with(|| b.updated_at.cmp(&a.updated_at))
                .then_with(|| a.id.cmp(&b.id))
        });
        let pending_total = sessions.iter().map(|s| s.pending.len()).sum();
        StateSnapshot { sessions, pending_total, revision: self.revision, generated_at: now }
    }
}

fn nonempty(value: &Option<String>) -> Option<String> {
    value.as_ref().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn drain_pending(session: &mut Session, effects: &mut Vec<Effect>) {
    for pending in session.pending.drain(..) {
        effects.push(Effect::RequestExpired {
            session_id: session.id.clone(),
            request_id: pending.id,
            kind: pending.kind,
        });
    }
}

fn validate_decision(pending: &PendingRequest, decision: &Decision) -> Result<(), String> {
    match pending.kind {
        PendingKind::Approval => match decision.decision {
            DecisionKind::AllowOnce | DecisionKind::Deny | DecisionKind::ReturnToClient => Ok(()),
            DecisionKind::AllowAlways => {
                let offered = pending
                    .approval
                    .as_ref()
                    .map(|a| a.allow_always || a.options.contains(&DecisionKind::AllowAlways))
                    .unwrap_or(false);
                if offered {
                    Ok(())
                } else {
                    Err("allow_always was not offered for this approval".to_string())
                }
            }
            DecisionKind::Answer => Err("approval requests cannot be answered with `answer`".to_string()),
        },
        PendingKind::Question => match decision.decision {
            DecisionKind::ReturnToClient => Ok(()),
            DecisionKind::Answer => {
                if decision.answers.is_empty() {
                    return Err("an answer decision requires at least one answer".to_string());
                }
                let question_ids: Vec<&str> = pending
                    .question
                    .as_ref()
                    .map(|q| q.questions.iter().map(|q| q.id.as_str()).collect())
                    .unwrap_or_default();
                for answer in &decision.answers {
                    if answer.question_id.trim().is_empty() {
                        return Err("answer.question_id must not be empty".to_string());
                    }
                    if !question_ids.is_empty() && !question_ids.contains(&answer.question_id.as_str()) {
                        return Err(format!("unknown question id `{}`", answer.question_id));
                    }
                    if answer.answer.as_list().iter().all(|s| s.trim().is_empty()) {
                        return Err("answer must not be empty".to_string());
                    }
                }
                Ok(())
            }
            other => Err(format!("`{}` is not valid for a question request", other.as_str())),
        },
        PendingKind::Plan => match decision.decision {
            DecisionKind::AllowOnce | DecisionKind::Deny | DecisionKind::ReturnToClient => Ok(()),
            DecisionKind::AllowAlways => Err("plan requests do not support `allow_always`".to_string()),
            DecisionKind::Answer => Err("plan feedback uses `reason` together with allow_once or deny".to_string()),
        },
    }
}

fn build_approval(ev: &Event) -> ApprovalInfo {
    if let Some(mut info) = ev.approval.clone() {
        if info.options.is_empty() {
            info.options = vec![DecisionKind::AllowOnce, DecisionKind::Deny];
        }
        if info.allow_always && !info.options.contains(&DecisionKind::AllowAlways) {
            info.options.push(DecisionKind::AllowAlways);
        }
        if info.title.as_deref().unwrap_or("").trim().is_empty() {
            info.title = ev
                .tool
                .as_ref()
                .map(|t| format!("{}: {}", t.name, truncate_chars(&t.summary_or_name(), 80)))
                .or_else(|| Some("Tool approval required".to_string()));
        }
        if info.command.as_deref().unwrap_or("").trim().is_empty() {
            info.command = ev.tool.as_ref().and_then(|t| t.pretty_input());
        }
        return info;
    }
    let tool = ev.tool.clone();
    let title = ev
        .title
        .clone()
        .or_else(|| tool.as_ref().map(|t| format!("{}: {}", t.name, truncate_chars(&t.summary_or_name(), 80))))
        .unwrap_or_else(|| "Tool approval required".to_string());
    let command = tool
        .as_ref()
        .and_then(|t| match &t.input {
            Some(serde_json::Value::Object(map)) => match map.get("command").or_else(|| map.get("cmd")) {
                Some(serde_json::Value::String(s)) if !s.trim().is_empty() => Some(s.clone()),
                _ => t.pretty_input(),
            },
            _ => t.pretty_input(),
        })
        .or_else(|| ev.text.clone());
    ApprovalInfo {
        title: Some(title),
        command,
        reason: None,
        risk: None,
        options: vec![DecisionKind::AllowOnce, DecisionKind::Deny],
        allow_always: false,
    }
}

fn build_question(ev: &Event) -> QuestionInfo {
    if let Some(info) = ev.question.clone() {
        if !info.questions.is_empty() {
            return info;
        }
    }
    let text = ev.text.clone().unwrap_or_else(|| "The agent has a question".to_string());
    QuestionInfo {
        questions: vec![QuestionItem {
            id: "q1".to_string(),
            header: ev.title.clone(),
            question: text,
            options: Vec::new(),
            multi_select: false,
            allow_custom: true,
        }],
        deferred: false,
    }
}

fn prune_resolved(resolved: &mut BTreeMap<String, ResolvedRecord>) {
    while resolved.len() > RESOLVED_HISTORY_LIMIT {
        let oldest = resolved.iter().min_by_key(|(_, r)| r.resolved_at).map(|(k, _)| k.clone());
        match oldest {
            Some(key) => {
                resolved.remove(&key);
            }
            None => break,
        }
    }
}

/// Collapse whitespace and cut to `max` characters, appending an ellipsis when cut.
pub fn truncate_chars(text: &str, max: usize) -> String {
    let collapsed: Vec<char> = text.split_whitespace().collect::<Vec<_>>().join(" ").chars().collect();
    if collapsed.len() <= max {
        collapsed.into_iter().collect()
    } else {
        let mut out: String = collapsed.into_iter().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// Derive a readable session title from the first prompt.
pub fn derive_title(text: &str) -> String {
    let first_line = text.lines().map(|l| l.trim()).find(|l| !l.is_empty()).unwrap_or("");
    let cleaned = first_line.trim_start_matches(['#', '>', '-', '*', ' ']).trim();
    if cleaned.is_empty() {
        "New session".to_string()
    } else {
        truncate_chars(cleaned, 48)
    }
}

/// Extract the display project name from a working directory path.
pub fn project_from_cwd(cwd: &str) -> Option<String> {
    let trimmed = cwd.trim_end_matches(['/', '\\']);
    let segment = trimmed.rsplit(['/', '\\']).next().unwrap_or("").trim();
    if segment.is_empty() || segment.ends_with(':') {
        None
    } else {
        Some(segment.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const T0: u64 = 1_700_000_000_000;

    fn cfg() -> ReducerConfig {
        ReducerConfig::default()
    }

    fn base(source: AgentSource, kind: EventKind, sid: &str) -> Event {
        let mut ev = Event::new(source, kind, sid);
        ev.ts = Some(T0);
        ev
    }

    fn started(state: &mut SessionState, sid: &str) -> Event {
        let mut ev = base(AgentSource::Dsh, EventKind::SessionStart, sid);
        ev.title = Some("Fix auth bug".into());
        ev.cwd = Some("C:/work/repo".into());
        ev.meta.model = Some("deepseek-v4".into());
        state.apply(&ev, T0, &cfg());
        ev
    }

    fn request_ev(state: &mut SessionState, sid: &str, kind: EventKind, rid: &str, at: u64) -> Event {
        let mut ev = base(AgentSource::Dsh, kind, sid);
        ev.request_id = Some(rid.into());
        match kind {
            EventKind::ApprovalRequest => {
                ev.title = Some("Run tests".into());
                ev.tool = Some(ToolInfo {
                    name: "Bash".into(),
                    input: Some(serde_json::json!({"command": "npm test"})),
                    summary: None,
                });
            }
            EventKind::Question => {
                ev.question = Some(QuestionInfo {
                    questions: vec![
                        QuestionItem {
                            id: "q1".into(),
                            header: Some("Framework".into()),
                            question: "Which test runner?".into(),
                            options: vec![
                                QuestionOption { label: "vitest".into(), description: None },
                                QuestionOption { label: "jest".into(), description: None },
                            ],
                            multi_select: false,
                            allow_custom: true,
                        },
                        QuestionItem {
                            id: "q2".into(),
                            header: Some("Checks".into()),
                            question: "Which checks?".into(),
                            options: vec![
                                QuestionOption { label: "lint".into(), description: None },
                                QuestionOption { label: "types".into(), description: None },
                            ],
                            multi_select: true,
                            allow_custom: false,
                        },
                    ],
                    deferred: false,
                });
            }
            EventKind::Plan => {
                ev.title = Some("Implementation plan".into());
                ev.text = Some("# Plan\n\n- step 1\n- step 2".into());
            }
            _ => {}
        }
        let out = state.apply(&ev, at, &cfg());
        assert!(out.accepted, "{:?}", out.error);
        ev
    }

    #[test]
    fn session_start_creates_idle_session_with_metadata() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Idle);
        assert_eq!(s.title.as_deref(), Some("Fix auth bug"));
        assert_eq!(s.project.as_deref(), Some("repo"));
        assert_eq!(s.cwd.as_deref(), Some("C:/work/repo"));
        assert_eq!(s.model.as_deref(), Some("deepseek-v4"));
        assert_eq!(s.agent, AgentSource::Dsh);
        assert_eq!(s.unread, 0);
        assert_eq!(s.started_at, T0);
        assert_eq!(s.revision, 1);
        assert_eq!(state.revision, 1);
    }

    #[test]
    fn prompt_moves_to_working_and_derives_title() {
        let mut state = SessionState::new();
        let mut ev = base(AgentSource::Dsh, EventKind::Prompt, "s1");
        ev.text = Some("  ## Fix the login timeout  \nmore details".into());
        ev.cwd = Some("C:/repo/my-app".into());
        let out = state.apply(&ev, T0 + 10, &cfg());
        assert!(out.accepted);
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Working);
        assert_eq!(s.title.as_deref(), Some("Fix the login timeout"));
        assert_eq!(s.project.as_deref(), Some("my-app"));
        assert_eq!(s.last_prompt.as_deref(), Some("## Fix the login timeout  \nmore details"));
        assert!(out.effects.contains(&Effect::StatusChanged {
            session_id: "s1".into(),
            from: SessionStatus::Idle,
            to: SessionStatus::Working
        }));
        assert!(matches!(out.effects.last(), Some(Effect::SessionChanged { .. })));
    }

    #[test]
    fn explicit_title_is_not_overwritten_by_prompt() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::Prompt, "s1");
        ev.text = Some("Please continue".into());
        state.apply(&ev, T0 + 1, &cfg());
        assert_eq!(state.session("s1").unwrap().title.as_deref(), Some("Fix auth bug"));
    }

    #[test]
    fn tool_lifecycle_tracks_current_step() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut start = base(AgentSource::Codex, EventKind::ToolStart, "s1");
        start.tool = Some(ToolInfo {
            name: "Bash".into(),
            input: Some(serde_json::json!({"command": "cargo test --all"})),
            summary: None,
        });
        state.apply(&start, T0 + 5, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Working);
        assert_eq!(s.current_step.as_deref(), Some("cargo test --all"));
        assert_eq!(s.current_tool.as_ref().unwrap().name, "Bash");
        assert_eq!(s.last_tool_name.as_deref(), Some("Bash"));

        let end = base(AgentSource::Codex, EventKind::ToolEnd, "s1");
        let out = state.apply(&end, T0 + 6, &cfg());
        assert!(out.accepted);
        let s = state.session("s1").unwrap();
        assert_eq!(s.current_tool, None);
        assert_eq!(s.current_step, None);
        assert_eq!(s.status, SessionStatus::Working);
    }

    #[test]
    fn approval_request_opens_card_and_is_idempotent() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::WaitingApproval);
        assert_eq!(s.pending.len(), 1);
        let p = s.current_pending().unwrap();
        assert_eq!(p.id, "r1");
        assert_eq!(p.kind, PendingKind::Approval);
        assert_eq!(p.tool.as_ref().unwrap().name, "Bash");
        let info = p.approval.as_ref().unwrap();
        assert_eq!(info.title.as_deref(), Some("Run tests"));
        assert_eq!(info.command.as_deref(), Some("npm test"));
        assert_eq!(info.options, vec![DecisionKind::AllowOnce, DecisionKind::Deny]);
        assert_eq!(p.expires_at, T0 + 100 + DEFAULT_PENDING_TTL_MS);

        // Redelivery of the same request id must not duplicate the card.
        let again = request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 200);
        let out = state.apply(&again, T0 + 200, &cfg());
        assert!(out.accepted && out.duplicate);
        assert_eq!(state.session("s1").unwrap().pending.len(), 1);
        assert_eq!(state.session("s1").unwrap().pending[0].created_at, T0 + 100);
    }

    #[test]
    fn approval_derives_card_from_tool_when_no_explicit_info() {
        let mut state = SessionState::new();
        let mut ev = base(AgentSource::Codex, EventKind::ApprovalRequest, "s1");
        ev.request_id = Some("r1".into());
        ev.tool = Some(ToolInfo {
            name: "Bash".into(),
            input: Some(serde_json::json!({"command": "rm -rf build"})),
            summary: None,
        });
        state.apply(&ev, T0, &cfg());
        let p = state.session("s1").unwrap().current_pending().unwrap().clone();
        let info = p.approval.unwrap();
        assert!(info.title.unwrap().contains("Bash"));
        assert_eq!(info.command.as_deref(), Some("rm -rf build"));
    }

    #[test]
    fn allow_once_resolves_and_is_remembered() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let out = state.decide(&Decision::new("r1", DecisionKind::AllowOnce), T0 + 110);
        let DecideOutcome::Resolved { session_id, effects, .. } = out else { panic!("expected resolved") };
        assert_eq!(session_id, "s1");
        assert!(effects.contains(&Effect::RequestResolved {
            session_id: "s1".into(),
            request_id: "r1".into(),
            kind: PendingKind::Approval,
            decision: DecisionKind::AllowOnce
        }));
        let s = state.session("s1").unwrap();
        assert!(s.pending.is_empty());
        assert_eq!(s.status, SessionStatus::Working);
        assert!(state.resolved.contains_key("r1"));

        // Re-delivery after resolution is reported as duplicate, not reopened.
        let mut again = base(AgentSource::Dsh, EventKind::ApprovalRequest, "s1");
        again.request_id = Some("r1".into());
        let out = state.apply(&again, T0 + 120, &cfg());
        assert!(out.duplicate && out.effects.is_empty());
        assert!(state.session("s1").unwrap().pending.is_empty());

        // Deciding again returns the recorded decision.
        match state.decide(&Decision::new("r1", DecisionKind::Deny), T0 + 130) {
            DecideOutcome::Duplicate { record, .. } => {
                assert_eq!(record.decision, DecisionKind::AllowOnce);
                assert_eq!(record.to_decision().decision, DecisionKind::AllowOnce);
            }
            other => panic!("expected duplicate, got {other:?}"),
        }
    }

    #[test]
    fn invalid_decisions_are_rejected_without_state_change() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let before = state.session("s1").unwrap().clone();

        let out = state.decide(&Decision::new("r1", DecisionKind::Answer), T0 + 110);
        assert!(matches!(out, DecideOutcome::Invalid { .. }));
        let out = state.decide(&Decision::new("r1", DecisionKind::AllowAlways), T0 + 110);
        assert!(matches!(out, DecideOutcome::Invalid { .. }));
        let out = state.decide(&Decision::new("unknown", DecisionKind::AllowOnce), T0 + 110);
        assert_eq!(out, DecideOutcome::NotFound);
        let mut bad = Decision::new("r1", DecisionKind::AllowOnce);
        bad.v = 99;
        assert!(matches!(state.decide(&bad, T0 + 110), DecideOutcome::Invalid { .. }));

        let after = state.session("s1").unwrap();
        assert_eq!(after.pending, before.pending);
        assert_eq!(after.status, SessionStatus::WaitingApproval);
    }

    #[test]
    fn allow_always_only_when_offered() {
        let mut state = SessionState::new();
        let mut ev = base(AgentSource::Codex, EventKind::ApprovalRequest, "s1");
        ev.request_id = Some("r1".into());
        ev.approval = Some(ApprovalInfo {
            title: Some("Edit file".into()),
            allow_always: true,
            ..ApprovalInfo::default()
        });
        state.apply(&ev, T0, &cfg());
        let p = state.session("s1").unwrap().current_pending().unwrap();
        assert!(p.approval.as_ref().unwrap().options.contains(&DecisionKind::AllowAlways));
        let out = state.decide(&Decision::new("r1", DecisionKind::AllowAlways), T0 + 1);
        assert!(matches!(out, DecideOutcome::Resolved { .. }));
    }

    #[test]
    fn return_to_client_releases_card() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let out = state.decide(&Decision::new("r1", DecisionKind::ReturnToClient), T0 + 110);
        assert!(matches!(out, DecideOutcome::Resolved { .. }));
        assert_eq!(
            state.resolved.get("r1").unwrap().decision,
            DecisionKind::ReturnToClient
        );
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::Working);
        assert!(state.session("s1").unwrap().pending.is_empty());
    }

    #[test]
    fn multiple_requests_queue_in_order() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        request_ev(&mut state, "s1", EventKind::Question, "r2", T0 + 101);
        request_ev(&mut state, "s1", EventKind::Plan, "r3", T0 + 102);
        let s = state.session("s1").unwrap();
        assert_eq!(s.pending.iter().map(|p| p.id.as_str()).collect::<Vec<_>>(), vec!["r1", "r2", "r3"]);
        assert_eq!(s.status, SessionStatus::WaitingApproval);

        state.decide(&Decision::new("r1", DecisionKind::Deny), T0 + 110);
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::WaitingQuestion);

        // Resolving out of order still keeps the head of the queue authoritative.
        state.decide(&Decision::new("r3", DecisionKind::AllowOnce), T0 + 111);
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::WaitingQuestion);

        let mut answer = Decision::new("r2", DecisionKind::Answer);
        answer.answers = vec![
            Answer { question_id: "q1".into(), answer: AnswerValue::Text("vitest".into()) },
            Answer { question_id: "q2".into(), answer: AnswerValue::List(vec!["lint".into(), "types".into()]) },
        ];
        let out = state.decide(&answer, T0 + 112);
        assert!(matches!(out, DecideOutcome::Resolved { .. }));
        let s = state.session("s1").unwrap();
        assert!(s.pending.is_empty());
        assert_eq!(s.status, SessionStatus::Working);
        let rec = state.resolved.get("r2").unwrap();
        assert_eq!(rec.answers.len(), 2);
        assert_eq!(rec.answers[1].answer.as_list(), vec!["lint".to_string(), "types".to_string()]);
    }

    #[test]
    fn question_answer_validation() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::Question, "r1", T0 + 100);
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::WaitingQuestion);
        let q = s.current_pending().unwrap().question.as_ref().unwrap();
        assert_eq!(q.questions.len(), 2);
        assert!(q.questions[1].multi_select);
        assert!(q.questions[0].allow_custom);

        // No answers at all.
        assert!(matches!(state.decide(&Decision::new("r1", DecisionKind::Answer), T0 + 1), DecideOutcome::Invalid { .. }));
        // Unknown question id.
        let mut bad = Decision::new("r1", DecisionKind::Answer);
        bad.answers = vec![Answer { question_id: "nope".into(), answer: AnswerValue::Text("x".into()) }];
        assert!(matches!(state.decide(&bad, T0 + 1), DecideOutcome::Invalid { .. }));
        // Blank answer.
        let mut blank = Decision::new("r1", DecisionKind::Answer);
        blank.answers = vec![Answer { question_id: "q1".into(), answer: AnswerValue::Text("  ".into()) }];
        assert!(matches!(state.decide(&blank, T0 + 1), DecideOutcome::Invalid { .. }));
        // Wrong decision kind.
        assert!(matches!(state.decide(&Decision::new("r1", DecisionKind::AllowOnce), T0 + 1), DecideOutcome::Invalid { .. }));
        // Valid single answer is enough for a multi-question request (partial answers allowed).
        let mut ok = Decision::new("r1", DecisionKind::Answer);
        ok.answers = vec![Answer { question_id: "q1".into(), answer: AnswerValue::Text("jest".into()) }];
        assert!(matches!(state.decide(&ok, T0 + 2), DecideOutcome::Resolved { .. }));
    }

    #[test]
    fn question_falls_back_to_text_when_payload_missing() {
        let mut state = SessionState::new();
        let mut ev = base(AgentSource::Dsh, EventKind::Question, "s1");
        ev.request_id = Some("r1".into());
        ev.text = Some("Should I continue?".into());
        ev.title = Some("Confirm".into());
        state.apply(&ev, T0, &cfg());
        let p = state.session("s1").unwrap().current_pending().unwrap().clone();
        let q = p.question.unwrap();
        assert_eq!(q.questions.len(), 1);
        assert_eq!(q.questions[0].id, "q1");
        assert_eq!(q.questions[0].question, "Should I continue?");
        assert_eq!(q.questions[0].header.as_deref(), Some("Confirm"));
        assert!(q.questions[0].allow_custom);
    }

    #[test]
    fn plan_request_and_feedback() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::Plan, "r1", T0 + 100);
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::WaitingPlan);
        let p = state.session("s1").unwrap().current_pending().unwrap().plan.clone().unwrap();
        assert_eq!(p.title.as_deref(), Some("Implementation plan"));
        assert!(p.body.contains("step 1"));
        assert!(p.allow_feedback);

        let mut reject = Decision::new("r1", DecisionKind::Deny);
        reject.reason = Some("请先补测试".into());
        let out = state.decide(&reject, T0 + 110);
        assert!(matches!(out, DecideOutcome::Resolved { .. }));
        let rec = state.resolved.get("r1").unwrap();
        assert_eq!(rec.reason.as_deref(), Some("请先补测试"));
        assert_eq!(rec.decision, DecisionKind::Deny);
        assert!(matches!(
            state.decide(&Decision::new("r1", DecisionKind::Answer), T0 + 120),
            DecideOutcome::Duplicate { .. }
        ));
    }

    #[test]
    fn turn_end_completed_marks_done_unread_and_clears_pending() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let mut ev = base(AgentSource::Dsh, EventKind::TurnEnd, "s1");
        ev.turn = Some(TurnInfo {
            outcome: TurnOutcome::Completed,
            text: Some("All tests pass.".into()),
            duration_ms: Some(12_000),
            error: None,
        });
        let out = state.apply(&ev, T0 + 500, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Done);
        assert_eq!(s.unread, 1);
        assert_eq!(s.last_result.as_deref(), Some("All tests pass."));
        assert!(s.pending.is_empty());
        assert!(out.effects.contains(&Effect::TurnFinished {
            session_id: "s1".into(),
            outcome: TurnOutcome::Completed
        }));
        assert!(out.effects.contains(&Effect::RequestExpired {
            session_id: "s1".into(),
            request_id: "r1".into(),
            kind: PendingKind::Approval
        }));
        // A late decision on the expired request is not found.
        assert_eq!(state.decide(&Decision::new("r1", DecisionKind::AllowOnce), T0 + 600), DecideOutcome::NotFound);
    }

    #[test]
    fn turn_end_error_and_interrupted() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::TurnEnd, "s1");
        ev.turn = Some(TurnInfo { outcome: TurnOutcome::Error, error: Some("rate limited".into()), ..Default::default() });
        let out = state.apply(&ev, T0 + 1, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Error);
        assert_eq!(s.last_error.as_deref(), Some("rate limited"));
        assert_eq!(s.unread, 1);
        assert!(out.effects.contains(&Effect::ErrorOccurred { session_id: "s1".into() }));

        // New prompt clears the error and unread count.
        let mut prompt = base(AgentSource::Dsh, EventKind::Prompt, "s1");
        prompt.text = Some("try again".into());
        state.apply(&prompt, T0 + 2, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Working);
        assert_eq!(s.unread, 0);
        assert_eq!(s.last_error, None);

        let mut ev = base(AgentSource::Dsh, EventKind::TurnEnd, "s1");
        ev.turn = Some(TurnInfo { outcome: TurnOutcome::Interrupted, ..Default::default() });
        state.apply(&ev, T0 + 3, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Interrupted);
        assert_eq!(s.unread, 0);
    }

    #[test]
    fn error_event_sets_error_state() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::Error, "s1");
        ev.text = Some("network unreachable".into());
        let out = state.apply(&ev, T0 + 1, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.status, SessionStatus::Error);
        assert_eq!(s.last_error.as_deref(), Some("network unreachable"));
        assert_eq!(s.unread, 1);
        assert!(out.effects.contains(&Effect::ErrorOccurred { session_id: "s1".into() }));
    }

    #[test]
    fn session_end_while_working_becomes_interrupted() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut prompt = base(AgentSource::Dsh, EventKind::Prompt, "s1");
        prompt.text = Some("do work".into());
        state.apply(&prompt, T0 + 1, &cfg());
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 2);
        let end = base(AgentSource::Dsh, EventKind::SessionEnd, "s1");
        let out = state.apply(&end, T0 + 3, &cfg());
        let s = state.session("s1").unwrap();
        assert!(s.ended);
        assert_eq!(s.ended_at, Some(T0 + 3));
        assert_eq!(s.status, SessionStatus::Interrupted);
        assert!(s.pending.is_empty());
        assert!(out.effects.iter().any(|e| matches!(e, Effect::RequestExpired { .. })));
    }

    #[test]
    fn mark_read_clears_unread_and_settles_terminal_states() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::TurnEnd, "s1");
        ev.turn = Some(TurnInfo { outcome: TurnOutcome::Completed, text: Some("done".into()), ..Default::default() });
        state.apply(&ev, T0 + 1, &cfg());
        assert_eq!(state.session("s1").unwrap().unread, 1);
        let effects = state.mark_read("s1", T0 + 2).unwrap();
        let s = state.session("s1").unwrap();
        assert_eq!(s.unread, 0);
        assert_eq!(s.status, SessionStatus::Idle);
        assert!(effects.iter().any(|e| matches!(e, Effect::StatusChanged { to: SessionStatus::Idle, .. })));
        assert!(state.mark_read("missing", T0).is_none());

        // Reading a working session only clears unread; it stays working.
        let mut prompt = base(AgentSource::Dsh, EventKind::Prompt, "s1");
        prompt.text = Some("next".into());
        state.apply(&prompt, T0 + 3, &cfg());
        state.mark_read("s1", T0 + 4);
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::Working);
    }

    #[test]
    fn archive_hides_from_snapshot_and_restore_brings_back() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        assert_eq!(state.snapshot(T0).sessions.len(), 1);
        state.archive("s1", true, T0 + 1).unwrap();
        let snap = state.snapshot(T0 + 1);
        assert!(snap.sessions.is_empty());
        assert_eq!(snap.pending_total, 0);
        state.archive("s1", false, T0 + 2).unwrap();
        assert_eq!(state.snapshot(T0 + 2).sessions.len(), 1);
        assert!(state.archive("missing", true, T0).is_none());
    }

    #[test]
    fn dismiss_removes_session_and_expires_pending() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let effects = state.dismiss("s1");
        assert!(effects.iter().any(|e| matches!(e, Effect::RequestExpired { request_id, .. } if request_id == "r1")));
        assert!(effects.iter().any(|e| matches!(e, Effect::SessionRemoved { .. })));
        assert!(state.session("s1").is_none());
        assert_eq!(state.decide(&Decision::new("r1", DecisionKind::AllowOnce), T0 + 200), DecideOutcome::NotFound);
        assert!(state.dismiss("missing").is_empty());
    }

    #[test]
    fn tick_expires_pending_and_reverts_to_working() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        let expiry = T0 + 100 + DEFAULT_PENDING_TTL_MS;
        assert!(state.tick(expiry - 1, &cfg()).is_empty());
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::WaitingApproval);
        let effects = state.tick(expiry, &cfg());
        assert!(effects.contains(&Effect::RequestExpired {
            session_id: "s1".into(),
            request_id: "r1".into(),
            kind: PendingKind::Approval
        }));
        let s = state.session("s1").unwrap();
        assert!(s.pending.is_empty());
        assert_eq!(s.status, SessionStatus::Working);
    }

    #[test]
    fn pending_ttl_hint_is_clamped() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::ApprovalRequest, "s1");
        ev.request_id = Some("r1".into());
        ev.meta.ttl_ms = Some(1);
        state.apply(&ev, T0, &cfg());
        assert_eq!(state.session("s1").unwrap().pending[0].expires_at, T0 + MIN_PENDING_TTL_MS);

        let mut ev = base(AgentSource::Dsh, EventKind::ApprovalRequest, "s2");
        ev.request_id = Some("r2".into());
        ev.meta.ttl_ms = Some(u64::MAX);
        state.apply(&ev, T0, &cfg());
        assert_eq!(state.session("s2").unwrap().pending[0].expires_at, T0 + MAX_PENDING_TTL_MS);
    }

    #[test]
    fn tick_stall_and_idle_cleanup() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut prompt = base(AgentSource::Dsh, EventKind::Prompt, "s1");
        prompt.text = Some("long task".into());
        state.apply(&prompt, T0, &cfg());

        // 4h after the last event a working session falls back to idle.
        let stall_at = T0 + DEFAULT_WORKING_STALL_MS;
        let effects = state.tick(stall_at, &cfg());
        assert!(effects.iter().any(|e| matches!(e, Effect::SessionChanged { session_id } if session_id == "s1")));
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::Idle);
        assert!(state.session("s1").unwrap().current_step.is_none());

        // Then the 2h idle cleanup removes it.
        assert_eq!(state.session("s1").unwrap().updated_at, stall_at);
        assert!(state.session("s1").is_some());
        let effects = state.tick(stall_at + DEFAULT_IDLE_CLEANUP_MS - 1, &cfg());
        assert!(effects.is_empty());
        assert!(state.session("s1").is_some());
        let effects = state.tick(stall_at + DEFAULT_IDLE_CLEANUP_MS, &cfg());
        assert!(effects.contains(&Effect::SessionRemoved { session_id: "s1".into() }));
        assert!(state.session("s1").is_none());
    }

    #[test]
    fn cleanup_can_be_disabled_and_never_removes_active_sessions() {
        let mut state = SessionState::new();
        started(&mut state, "idle");
        let mut prompt = base(AgentSource::Dsh, EventKind::Prompt, "work");
        prompt.text = Some("working".into());
        state.apply(&prompt, T0, &cfg());
        let mut no_cleanup = cfg();
        no_cleanup.idle_cleanup_ms = None;
        no_cleanup.working_stall_ms = u64::MAX;
        assert!(state.tick(T0 + 365 * 24 * 3600 * 1000, &no_cleanup).is_empty());
        assert!(state.session("idle").is_some());
        assert!(state.session("work").is_some());
    }

    #[test]
    fn pending_requests_keep_session_alive_past_cleanup_window() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::ApprovalRequest, "s1");
        ev.request_id = Some("r1".into());
        ev.meta.ttl_ms = Some(MAX_PENDING_TTL_MS);
        state.apply(&ev, T0, &cfg());
        // Beyond the idle cleanup TTL but within the pending TTL: still waiting, still visible.
        let out = state.tick(T0 + DEFAULT_IDLE_CLEANUP_MS + 1, &cfg());
        assert!(out.is_empty());
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::WaitingApproval);
    }

    #[test]
    fn snapshot_orders_by_card_priority_then_recency() {
        let mut state = SessionState::new();
        // idle session (oldest)
        started(&mut state, "idle");
        // working session
        let mut p = base(AgentSource::Dsh, EventKind::Prompt, "work");
        p.text = Some("working".into());
        state.apply(&p, T0 + 1, &cfg());
        // done session
        let mut done = base(AgentSource::Dsh, EventKind::TurnEnd, "done");
        done.turn = Some(TurnInfo { outcome: TurnOutcome::Completed, text: Some("ok".into()), ..Default::default() });
        state.apply(&done, T0 + 2, &cfg());
        // error session
        let mut err = base(AgentSource::Dsh, EventKind::Error, "err");
        err.text = Some("boom".into());
        state.apply(&err, T0 + 3, &cfg());
        // waiting session
        let mut wait = base(AgentSource::Dsh, EventKind::Question, "wait");
        wait.request_id = Some("r1".into());
        wait.text = Some("Which?".into());
        state.apply(&wait, T0 + 4, &cfg());

        let snap = state.snapshot(T0 + 10);
        let ids: Vec<&str> = snap.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, vec!["wait", "err", "work", "done", "idle"]);
        assert_eq!(snap.pending_total, 1);
        assert_eq!(snap.revision, state.revision);
    }

    #[test]
    fn unknown_event_kind_is_ignored_and_invalid_events_rejected() {
        let mut state = SessionState::new();
        let ev = base(AgentSource::Dsh, EventKind::Unknown, "s1");
        let out = state.apply(&ev, T0, &cfg());
        assert!(out.accepted && out.duplicate);
        assert!(state.sessions.is_empty());

        let mut bad = base(AgentSource::Dsh, EventKind::Prompt, "  ");
        bad.text = Some("x".into());
        let out = state.apply(&bad, T0, &cfg());
        assert!(!out.accepted);
        assert!(out.error.unwrap().contains("session_id"));
        assert!(state.sessions.is_empty());
    }

    #[test]
    fn state_serde_roundtrip_preserves_pending_and_history() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        request_ev(&mut state, "s1", EventKind::ApprovalRequest, "r1", T0 + 100);
        request_ev(&mut state, "s1", EventKind::Plan, "r2", T0 + 101);
        state.decide(&Decision::new("r2", DecisionKind::AllowOnce), T0 + 102);
        let json = serde_json::to_string(&state).unwrap();
        let back: SessionState = serde_json::from_str(&json).unwrap();
        assert_eq!(back.sessions.len(), 1);
        assert_eq!(back.session("s1").unwrap().pending.len(), 1);
        assert_eq!(back.session("s1").unwrap().status, SessionStatus::WaitingApproval);
        assert!(back.resolved.contains_key("r2"));
        assert_eq!(back.revision, state.revision);
    }

    #[test]
    fn resolved_history_is_bounded() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        for i in 0..(RESOLVED_HISTORY_LIMIT + 10) {
            let rid = format!("r{i}");
            request_ev(&mut state, "s1", EventKind::ApprovalRequest, &rid, T0 + i as u64);
            state.decide(&Decision::new(&rid, DecisionKind::AllowOnce), T0 + i as u64 + 1);
        }
        assert_eq!(state.resolved.len(), RESOLVED_HISTORY_LIMIT);
        assert!(state.resolved.contains_key(&format!("r{}", RESOLVED_HISTORY_LIMIT + 9)));
        assert!(!state.resolved.contains_key("r0"));
    }

    #[test]
    fn metadata_merging_updates_model_and_env() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut ev = base(AgentSource::Dsh, EventKind::ToolStart, "s1");
        ev.tool = Some(ToolInfo { name: "Read".into(), input: None, summary: None });
        ev.meta.effort = Some("high".into());
        ev.meta.speed_tps = Some(42.5);
        ev.meta.pid = Some(4242);
        ev.meta.terminal = Some("windows-terminal".into());
        ev.meta.branch = Some("feat/x".into());
        ev.meta.subagent_count = Some(2);
        ev.meta.env.insert("WT_SESSION".into(), "{guid}".into());
        ev.meta.extra.insert("anything".into(), serde_json::json!(true));
        state.apply(&ev, T0 + 1, &cfg());
        let s = state.session("s1").unwrap();
        assert_eq!(s.effort.as_deref(), Some("high"));
        assert_eq!(s.speed_tps, Some(42.5));
        assert_eq!(s.pid, Some(4242));
        assert_eq!(s.terminal.as_deref(), Some("windows-terminal"));
        assert_eq!(s.branch.as_deref(), Some("feat/x"));
        assert_eq!(s.subagent_count, 2);
        assert_eq!(s.env.get("WT_SESSION").map(String::as_str), Some("{guid}"));
        // Negative/NaN speed is ignored.
        let mut ev2 = base(AgentSource::Dsh, EventKind::ToolEnd, "s1");
        ev2.meta.speed_tps = Some(f64::NAN);
        state.apply(&ev2, T0 + 2, &cfg());
        assert_eq!(state.session("s1").unwrap().speed_tps, Some(42.5));
    }

    #[test]
    fn title_and_project_helpers() {
        assert_eq!(derive_title("\n\n  Hello   world  \nsecond"), "Hello world");
        assert_eq!(derive_title("### Heading"), "Heading");
        assert_eq!(derive_title("   "), "New session");
        let long = "a".repeat(100);
        let title = derive_title(&long);
        assert_eq!(title.chars().count(), 48);
        assert!(title.ends_with('…'));
        assert_eq!(project_from_cwd("C:/work/repo/"), Some("repo".into()));
        assert_eq!(project_from_cwd("C:\\work\\repo"), Some("repo".into()));
        assert_eq!(project_from_cwd("C:\\"), None);
        assert_eq!(project_from_cwd(""), None);
    }

    #[test]
    fn custom_reducer_config_is_respected() {
        let mut state = SessionState::new();
        started(&mut state, "s1");
        let mut custom = ReducerConfig { idle_cleanup_ms: Some(30 * 60 * 1000), working_stall_ms: 10 * 60 * 1000, pending_ttl_ms: 10_000 };
        // Pending TTL default comes from config when the event carries no hint.
        let mut ev = base(AgentSource::Dsh, EventKind::ApprovalRequest, "s1");
        ev.request_id = Some("r1".into());
        state.apply(&ev, T0 + 1000, &custom);
        assert_eq!(state.session("s1").unwrap().pending[0].expires_at, T0 + 11_000);
        state.tick(T0 + 11_000, &custom);
        // Stall after 10 min.
        state.tick(T0 + 1000 + 10 * 60 * 1000 + 1, &custom);
        assert_eq!(state.session("s1").unwrap().status, SessionStatus::Idle);
        state.tick(T0 + 1000 + 10 * 60 * 1000 + 1 + 30 * 60 * 1000, &custom);
        assert!(state.session("s1").is_none());
        custom.idle_cleanup_ms = Some(u64::MAX);
        let _ = custom;
    }
}
