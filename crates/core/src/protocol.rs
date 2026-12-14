//! WinIsland wire protocol v1.
//!
//! One normalised event envelope feeds the reducer regardless of which agent
//! produced it. Decisions travel back in a matching envelope. The same types
//! are used over the loopback HTTP API (JavaScript plugins) and the named pipe
//! (the `winisland-hook` helper binary).

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// Protocol version spoken by every WinIsland component.
pub const PROTOCOL_VERSION: u32 = 1;
/// Hard cap for one length-prefixed pipe frame (4-byte little-endian length + JSON).
pub const MAX_PIPE_FRAME_BYTES: usize = 256 * 1024;
/// Hard cap for one loopback HTTP request body.
pub const MAX_HTTP_BODY_BYTES: usize = 128 * 1024;
/// Default timeout for long-polling a decision or a navigation request.
pub const DEFAULT_POLL_TIMEOUT_MS: u64 = 25_000;
/// Maximum long-poll timeout accepted by the core.
pub const MAX_POLL_TIMEOUT_MS: u64 = 120_000;

fn default_version() -> u32 {
    PROTOCOL_VERSION
}

fn default_event_type() -> String {
    "event".to_string()
}

fn default_decision_type() -> String {
    "decision".to_string()
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("unsupported protocol version {0}")]
    UnsupportedVersion(u32),
    #[error("missing required field `{0}`")]
    MissingField(&'static str),
    #[error("invalid field `{0}`: {1}")]
    InvalidField(&'static str, String),
    #[error("frame of {0} bytes exceeds the limit of {1} bytes")]
    FrameTooLarge(usize, usize),
    #[error("empty frame")]
    EmptyFrame,
    #[error("malformed JSON: {0}")]
    Json(#[from] serde_json::Error),
}

impl ProtocolError {
    /// Stable machine-readable error code used by local HTTP responses.
    pub fn code(&self) -> &'static str {
        match self {
            ProtocolError::UnsupportedVersion(_) => "unsupported_version",
            ProtocolError::MissingField(_) => "missing_field",
            ProtocolError::InvalidField(_, _) => "invalid_field",
            ProtocolError::FrameTooLarge(_, _) => "frame_too_large",
            ProtocolError::EmptyFrame => "empty_frame",
            ProtocolError::Json(_) => "malformed_json",
        }
    }
}

/// Which agent produced the event. Unknown values are preserved so a newer
/// adapter can be recorded without breaking older cores.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentSource {
    Codex,
    Antigravity,
    Dsh,
    #[serde(other)]
    Unknown,
}

impl AgentSource {
    pub fn as_str(self) -> &'static str {
        match self {
            AgentSource::Codex => "codex",
            AgentSource::Antigravity => "antigravity",
            AgentSource::Dsh => "dsh",
            AgentSource::Unknown => "unknown",
        }
    }

    /// Best-effort parse from CLI/env aliases.
    pub fn parse_lenient(raw: &str) -> AgentSource {
        match raw.trim().to_ascii_lowercase().as_str() {
            "codex" | "openai-codex" => AgentSource::Codex,
            "antigravity" | "antigravity-ide" | "agy" => AgentSource::Antigravity,
            "dsh" | "deepseek-harness" | "deepseek_harness" | "deepseek" => AgentSource::Dsh,
            _ => AgentSource::Unknown,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EventKind {
    SessionStart,
    Prompt,
    ToolStart,
    ToolEnd,
    ApprovalRequest,
    Question,
    Plan,
    TurnEnd,
    SessionEnd,
    Error,
    #[serde(other)]
    Unknown,
}

impl EventKind {
    pub fn as_str(self) -> &'static str {
        match self {
            EventKind::SessionStart => "session_start",
            EventKind::Prompt => "prompt",
            EventKind::ToolStart => "tool_start",
            EventKind::ToolEnd => "tool_end",
            EventKind::ApprovalRequest => "approval_request",
            EventKind::Question => "question",
            EventKind::Plan => "plan",
            EventKind::TurnEnd => "turn_end",
            EventKind::SessionEnd => "session_end",
            EventKind::Error => "error",
            EventKind::Unknown => "unknown",
        }
    }

    /// True for events that open a blocking request which expects a decision.
    pub fn is_request(self) -> bool {
        matches!(
            self,
            EventKind::ApprovalRequest | EventKind::Question | EventKind::Plan
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct Meta {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub effort: Option<String>,
    /// Output speed in tokens per second, when the agent exposes it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub speed_tps: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    /// Terminal or IDE hint: `windows-terminal`, `vscode`, `wezterm`, ...
    #[serde(skip_serializing_if = "Option::is_none")]
    pub terminal: Option<String>,
    /// Environment subset captured by the hook helper (WT_SESSION, TERM_PROGRAM, ...).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub env: BTreeMap<String, String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subagent_count: Option<u32>,
    /// Pending-request lifetime hint from the adapter; clamped by the reducer.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ttl_ms: Option<u64>,
    /// Forward-compatible extras.
    #[serde(flatten)]
    pub extra: Map<String, Value>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ToolInfo {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input: Option<Value>,
    /// Human readable one-line summary (e.g. the shell command).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl ToolInfo {
    pub fn summary_or_name(&self) -> String {
        if let Some(s) = self.summary.as_ref().filter(|s| !s.trim().is_empty()) {
            return s.clone();
        }
        if let Some(Value::Object(map)) = &self.input {
            for key in ["command", "cmd", "file_path", "path", "query", "pattern", "url"] {
                if let Some(Value::String(v)) = map.get(key) {
                    if !v.trim().is_empty() {
                        return v.clone();
                    }
                }
            }
        }
        if let Some(Value::String(s)) = &self.input {
            return s.clone();
        }
        self.name.clone()
    }

    /// Compact multi-line rendering of the tool input for approval cards.
    pub fn pretty_input(&self) -> Option<String> {
        match &self.input {
            None | Some(Value::Null) => None,
            Some(Value::String(s)) => Some(s.clone()),
            Some(other) => serde_json::to_string_pretty(other).ok(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RiskLevel {
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ApprovalInfo {
    /// Action summary shown as the card title.
    #[serde(default)]
    pub title: Option<String>,
    /// Full command or serialized parameters.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub risk: Option<RiskLevel>,
    /// Decisions the agent can honour. `return_to_client` is always implicit.
    #[serde(default)]
    pub options: Vec<DecisionKind>,
    #[serde(default)]
    pub allow_always: bool,
}

impl Default for ApprovalInfo {
    fn default() -> Self {
        Self {
            title: None,
            command: None,
            reason: None,
            risk: None,
            options: vec![DecisionKind::AllowOnce, DecisionKind::Deny],
            allow_always: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionOption {
    pub label: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionItem {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub header: Option<String>,
    pub question: String,
    #[serde(default)]
    pub options: Vec<QuestionOption>,
    #[serde(default)]
    pub multi_select: bool,
    #[serde(default)]
    pub allow_custom: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct QuestionInfo {
    pub questions: Vec<QuestionItem>,
    /// Deferred questions (e.g. DSH `userQuestions.continued`) can be answered later.
    #[serde(default)]
    pub deferred: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PlanInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    /// Markdown body of the plan.
    pub body: String,
    #[serde(default)]
    pub allow_feedback: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TurnOutcome {
    #[default]
    Completed,
    Error,
    Interrupted,
    #[serde(other)]
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct TurnInfo {
    pub outcome: TurnOutcome,
    /// Final assistant message (Markdown) for completion cards.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// The normalised event envelope. All fields except `source`, `kind` and
/// `session_id` are optional so each adapter only fills what it knows.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Event {
    #[serde(default = "default_version")]
    pub v: u32,
    #[serde(rename = "type", default = "default_event_type")]
    pub typ: String,
    pub source: AgentSource,
    pub kind: EventKind,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ts: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tool: Option<ToolInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval: Option<ApprovalInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub question: Option<QuestionInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub turn: Option<TurnInfo>,
    #[serde(default, skip_serializing_if = "Meta::is_empty")]
    pub meta: Meta,
    /// Raw adapter payload for debugging and future fields.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<Value>,
}

impl Meta {
    pub fn is_empty(&self) -> bool {
        self.model.is_none()
            && self.effort.is_none()
            && self.speed_tps.is_none()
            && self.pid.is_none()
            && self.terminal.is_none()
            && self.env.is_empty()
            && self.agent_version.is_none()
            && self.branch.is_none()
            && self.repo.is_none()
            && self.subagent_count.is_none()
            && self.ttl_ms.is_none()
            && self.extra.is_empty()
    }
}

impl Event {
    pub fn new(source: AgentSource, kind: EventKind, session_id: impl Into<String>) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            typ: default_event_type(),
            source,
            kind,
            session_id: session_id.into(),
            turn_id: None,
            request_id: None,
            ts: None,
            cwd: None,
            title: None,
            text: None,
            tool: None,
            approval: None,
            question: None,
            turn: None,
            meta: Meta::default(),
            raw: None,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.v != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.v));
        }
        if self.session_id.trim().is_empty() {
            return Err(ProtocolError::MissingField("session_id"));
        }
        if self.session_id.len() > 512 {
            return Err(ProtocolError::InvalidField("session_id", "too long".into()));
        }
        if !matches!(self.typ.as_str(), "event") {
            return Err(ProtocolError::InvalidField("type", format!("expected `event`, got `{}`", self.typ)));
        }
        if self.kind.is_request() {
            match self.request_id.as_deref() {
                Some(id) if !id.trim().is_empty() => {}
                _ => return Err(ProtocolError::MissingField("request_id")),
            }
        }
        if self.kind == EventKind::Question {
            if let Some(q) = &self.question {
                if q.questions.is_empty() {
                    return Err(ProtocolError::InvalidField("question.questions", "empty".into()));
                }
            } else if self.text.as_deref().unwrap_or("").trim().is_empty() {
                return Err(ProtocolError::MissingField("question"));
            }
        }
        Ok(())
    }
}

/// A decision value. `Answer` is only valid for question requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionKind {
    AllowOnce,
    AllowAlways,
    Deny,
    Answer,
    ReturnToClient,
}

impl DecisionKind {
    pub fn as_str(self) -> &'static str {
        match self {
            DecisionKind::AllowOnce => "allow_once",
            DecisionKind::AllowAlways => "allow_always",
            DecisionKind::Deny => "deny",
            DecisionKind::Answer => "answer",
            DecisionKind::ReturnToClient => "return_to_client",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AnswerValue {
    Text(String),
    List(Vec<String>),
}

impl AnswerValue {
    pub fn as_list(&self) -> Vec<String> {
        match self {
            AnswerValue::Text(s) => vec![s.clone()],
            AnswerValue::List(items) => items.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Answer {
    pub question_id: String,
    pub answer: AnswerValue,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Decision {
    #[serde(default = "default_version")]
    pub v: u32,
    #[serde(rename = "type", default = "default_decision_type")]
    pub typ: String,
    pub request_id: String,
    pub decision: DecisionKind,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub answers: Vec<Answer>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Decision {
    pub fn new(request_id: impl Into<String>, decision: DecisionKind) -> Self {
        Self {
            v: PROTOCOL_VERSION,
            typ: default_decision_type(),
            request_id: request_id.into(),
            decision,
            answers: Vec::new(),
            reason: None,
        }
    }

    pub fn validate(&self) -> Result<(), ProtocolError> {
        if self.v != PROTOCOL_VERSION {
            return Err(ProtocolError::UnsupportedVersion(self.v));
        }
        if self.request_id.trim().is_empty() {
            return Err(ProtocolError::MissingField("request_id"));
        }
        if !matches!(self.typ.as_str(), "decision") {
            return Err(ProtocolError::InvalidField("type", format!("expected `decision`, got `{}`", self.typ)));
        }
        Ok(())
    }
}

// ---------------------------------------------------------------------------
// Named-pipe frames (helper <-> core)
// ---------------------------------------------------------------------------

/// Frames exchanged over the per-user named pipe. Encoded as a 4-byte
/// little-endian length followed by UTF-8 JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "frame", rename_all = "snake_case")]
pub enum PipeMessage {
    Hello {
        v: u32,
        pid: u32,
        source: AgentSource,
        #[serde(default)]
        argv: Vec<String>,
    },
    Event {
        event: Event,
    },
    Ack {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        accepted: bool,
        #[serde(default)]
        duplicate: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        error: Option<String>,
    },
    Decision {
        decision: Decision,
    },
    Ping,
    Pong,
}

/// Names of environment variables the helper forwards inside `meta.env`.
pub const CAPTURED_ENV_VARS: &[&str] = &[
    "WT_SESSION",
    "WT_PROFILE_ID",
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM",
    "VSCODE_IPC_HOOK_CLI",
    "VSCODE_CWD",
    "CODEX_HOME",
    "CODEX_SANDBOX",
    "CODEX_MANAGED_BY_NPM",
    "ANTIGRAVITY_HOME",
    "DSH_HOME",
    "DSH_PROFILE",
    "DSH_SESSION_ID",
    "WSL_DISTRO_NAME",
    "WSL_INTEROP",
    "SSH_CONNECTION",
    "SSH_TTY",
    "WEZTERM_PANE",
    "WEZTERM_EXECUTABLE",
    "SESSIONNAME",
];

/// Compute a short stable hash of a string (FNV-1a 64-bit) used for
/// per-user pipe names. Not a security primitive.
pub fn fnv1a64(input: &str) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in input.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

/// Pipe name for the current user: `winisland-<16 hex of user identity>`.
pub fn pipe_name_for(user_key: &str) -> String {
    format!("winisland-{:016x}", fnv1a64(user_key))
}

// ---------------------------------------------------------------------------
// Length-prefixed framing
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub enum FrameError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("frame of {0} bytes exceeds the limit of {1} bytes")]
    TooLarge(usize, usize),
    #[error("empty frame")]
    Empty,
    #[error("invalid JSON frame: {0}")]
    Json(#[from] serde_json::Error),
}

fn check_len(len: usize, max: usize) -> Result<usize, FrameError> {
    if len == 0 {
        return Err(FrameError::Empty);
    }
    if len > max {
        return Err(FrameError::TooLarge(len, max));
    }
    Ok(len)
}

/// Encode a value as `[u32 LE length][JSON bytes]`.
pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, FrameError> {
    let payload = serde_json::to_vec(value)?;
    let len = check_len(payload.len(), MAX_PIPE_FRAME_BYTES)?;
    let mut out = Vec::with_capacity(4 + len);
    out.extend_from_slice(&(len as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

/// Decode a single complete frame produced by [`encode_frame`].
pub fn decode_frame<T: DeserializeOwned>(frame: &[u8]) -> Result<T, FrameError> {
    if frame.len() < 4 {
        return Err(FrameError::Empty);
    }
    let len = u32::from_le_bytes([frame[0], frame[1], frame[2], frame[3]]) as usize;
    let len = check_len(len, MAX_PIPE_FRAME_BYTES)?;
    if frame.len() < 4 + len {
        return Err(FrameError::Io(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "truncated frame",
        )));
    }
    Ok(serde_json::from_slice(&frame[4..4 + len])?)
}

/// Write one length-prefixed JSON frame.
pub async fn write_frame<W, T>(writer: &mut W, value: &T) -> Result<(), FrameError>
where
    W: AsyncWrite + Unpin + ?Sized,
    T: Serialize,
{
    let bytes = encode_frame(value)?;
    writer.write_all(&bytes).await?;
    writer.flush().await?;
    Ok(())
}

/// Read one length-prefixed JSON frame. Returns `Ok(None)` on a clean EOF
/// before any byte of the length prefix is read.
pub async fn read_frame<R, T>(reader: &mut R) -> Result<Option<T>, FrameError>
where
    R: AsyncRead + Unpin + ?Sized,
    T: DeserializeOwned,
{
    let mut len_buf = [0u8; 4];
    let mut filled = 0usize;
    while filled < 4 {
        let n = reader.read(&mut len_buf[filled..]).await?;
        if n == 0 {
            if filled == 0 {
                return Ok(None);
            }
            return Err(FrameError::Io(std::io::Error::new(
                std::io::ErrorKind::UnexpectedEof,
                "truncated length prefix",
            )));
        }
        filled += n;
    }
    let len = u32::from_le_bytes(len_buf) as usize;
    let len = check_len(len, MAX_PIPE_FRAME_BYTES)?;
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    Ok(Some(serde_json::from_slice(&payload)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn event_envelope_roundtrip() {
        let mut ev = Event::new(AgentSource::Dsh, EventKind::ApprovalRequest, "sess_1");
        ev.request_id = Some("req_1".into());
        ev.title = Some("fix auth bug".into());
        ev.cwd = Some("C:/repo".into());
        ev.tool = Some(ToolInfo {
            name: "Bash".into(),
            input: Some(serde_json::json!({"command": "npm test"})),
            summary: None,
        });
        ev.approval = Some(ApprovalInfo {
            title: Some("运行测试".into()),
            command: Some("npm test".into()),
            reason: Some("验证修复".into()),
            risk: Some(RiskLevel::Low),
            options: vec![DecisionKind::AllowOnce, DecisionKind::Deny],
            allow_always: false,
        });
        ev.meta.model = Some("gpt-5-codex".into());
        ev.meta.extra.insert("custom".into(), serde_json::json!(1));
        ev.validate().unwrap();

        let json = serde_json::to_string(&ev).unwrap();
        let back: Event = serde_json::from_str(&json).unwrap();
        assert_eq!(back, ev);
        assert!(json.contains("\"type\":\"event\""));
        assert!(json.contains("\"v\":1"));
        assert!(json.contains("\"approval_request\""));
    }

    #[test]
    fn minimal_event_defaults_are_filled() {
        let json = r#"{"source":"codex","kind":"prompt","session_id":"s1","text":"hello"}"#;
        let ev: Event = serde_json::from_str(json).unwrap();
        assert_eq!(ev.v, PROTOCOL_VERSION);
        assert_eq!(ev.typ, "event");
        assert_eq!(ev.kind, EventKind::Prompt);
        ev.validate().unwrap();
    }

    #[test]
    fn unknown_kind_and_source_are_forward_compatible() {
        let ev: Event =
            serde_json::from_str(r#"{"source":"future-agent","kind":"future_kind","session_id":"s"}"#).unwrap();
        assert_eq!(ev.source, AgentSource::Unknown);
        assert_eq!(ev.kind, EventKind::Unknown);
        ev.validate().unwrap();
    }

    #[test]
    fn request_events_require_request_id() {
        let ev = Event::new(AgentSource::Dsh, EventKind::ApprovalRequest, "s1");
        let err = ev.validate().unwrap_err();
        assert_eq!(err.code(), "missing_field");
        assert!(err.to_string().contains("request_id"));
    }

    #[test]
    fn rejects_other_protocol_version_and_empty_session() {
        let mut ev = Event::new(AgentSource::Dsh, EventKind::Prompt, "");
        assert_eq!(ev.validate().unwrap_err().code(), "missing_field");
        ev.session_id = "s".into();
        ev.v = 2;
        assert_eq!(ev.validate().unwrap_err().code(), "unsupported_version");
    }

    #[test]
    fn question_without_payload_requires_text_fallback() {
        let mut ev = Event::new(AgentSource::Dsh, EventKind::Question, "s");
        ev.request_id = Some("r".into());
        assert!(ev.validate().is_err());
        ev.text = Some("Pick one".into());
        ev.validate().unwrap();
    }

    #[test]
    fn decision_roundtrip_with_mixed_answer_values() {
        let mut d = Decision::new("req_1", DecisionKind::Answer);
        d.answers = vec![
            Answer { question_id: "q1".into(), answer: AnswerValue::Text("custom".into()) },
            Answer { question_id: "q2".into(), answer: AnswerValue::List(vec!["a".into(), "b".into()]) },
            Answer { question_id: "q3".into(), answer: AnswerValue::List(vec![]) },
        ];
        d.validate().unwrap();
        let json = serde_json::to_string(&d).unwrap();
        let back: Decision = serde_json::from_str(&json).unwrap();
        assert_eq!(back, d);
        assert!(json.contains(r#""answer":"custom""#));
        assert!(json.contains(r#""answer":["a","b"]"#));
    }

    #[test]
    fn pipe_messages_roundtrip_and_frames() {
        let msgs = vec![
            PipeMessage::Hello { v: 1, pid: 42, source: AgentSource::Codex, argv: vec!["--source".into(), "codex".into()] },
            PipeMessage::Event { event: Event::new(AgentSource::Codex, EventKind::SessionStart, "s1") },
            PipeMessage::Ack { request_id: Some("r".into()), accepted: true, duplicate: false, error: None },
            PipeMessage::Decision { decision: Decision::new("r", DecisionKind::AllowOnce) },
            PipeMessage::Ping,
            PipeMessage::Pong,
        ];
        for msg in msgs {
            let frame = encode_frame(&msg).unwrap();
            let decoded: PipeMessage = decode_frame(&frame).unwrap();
            assert_eq!(decoded, msg);
        }
    }

    #[test]
    fn oversized_frames_are_rejected() {
        let big = "x".repeat(MAX_PIPE_FRAME_BYTES + 1);
        let msg = PipeMessage::Ack { request_id: None, accepted: false, duplicate: false, error: Some(big) };
        let err = encode_frame(&msg).unwrap_err();
        assert!(matches!(err, FrameError::TooLarge(_, _)));

        let mut forged = Vec::new();
        forged.extend_from_slice(&((MAX_PIPE_FRAME_BYTES + 1) as u32).to_le_bytes());
        forged.extend_from_slice(b"{}");
        let err = decode_frame::<PipeMessage>(&forged).unwrap_err();
        assert!(matches!(err, FrameError::TooLarge(_, _)));
    }

    #[tokio::test]
    async fn async_frame_stream_roundtrip_and_clean_eof() {
        let (mut a, mut b) = tokio::io::duplex(4096);
        let msg = PipeMessage::Ack { request_id: Some("r".into()), accepted: true, duplicate: false, error: None };
        let writer = tokio::spawn(async move {
            write_frame(&mut a, &msg.clone()).await.unwrap();
            write_frame(&mut a, &PipeMessage::Ping).await.unwrap();
        });
        let first: PipeMessage = read_frame(&mut b).await.unwrap().unwrap();
        assert!(matches!(first, PipeMessage::Ack { accepted: true, .. }));
        let second: PipeMessage = read_frame(&mut b).await.unwrap().unwrap();
        assert_eq!(second, PipeMessage::Ping);
        writer.await.unwrap();
        let eof: Option<PipeMessage> = read_frame(&mut b).await.unwrap();
        assert!(eof.is_none());
    }

    #[test]
    fn pipe_names_are_stable_and_distinct() {
        assert_eq!(pipe_name_for("user-a"), pipe_name_for("user-a"));
        assert_ne!(pipe_name_for("user-a"), pipe_name_for("user-b"));
        assert!(pipe_name_for("user-a").starts_with("winisland-"));
        assert_eq!(pipe_name_for("user-a").len(), "winisland-".len() + 16);
    }

    #[test]
    fn tool_summary_prefers_explicit_summary() {
        let tool = ToolInfo {
            name: "Bash".into(),
            input: Some(serde_json::json!({"command": "cargo test"})),
            summary: None,
        };
        assert_eq!(tool.summary_or_name(), "cargo test");
        let tool = ToolInfo { summary: Some("run tests".into()), ..tool };
        assert_eq!(tool.summary_or_name(), "run tests");
        let tool = ToolInfo { name: "Read".into(), input: None, summary: None };
        assert_eq!(tool.summary_or_name(), "Read");
    }
}
