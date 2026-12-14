//! WinIsland domain core.
//!
//! The crate is deliberately free of UI concerns: it owns the wire protocol,
//! the single session state reducer, SQLite persistence, the usage alert state
//! machine and the local service surface (named pipe + loopback HTTP).

pub mod adapters;
pub mod engine;
pub mod paths;
pub mod protocol;
pub mod server;
pub mod state;
pub mod store;
pub mod usage;

pub use engine::{
    AppSnapshot, Engine, EngineError, IngestResult, NavigationTarget, WaitRegistration,
};
pub use protocol::{
    AgentSource, Answer, AnswerValue, ApprovalInfo, Decision, DecisionKind, Event, EventKind, Meta,
    PlanInfo, QuestionInfo, QuestionItem, QuestionOption, ToolInfo, TurnInfo, TurnOutcome,
};
pub use state::{
    ApplyOutcome, DecideOutcome, Effect, PendingKind, PendingRequest, ReducerConfig, Session,
    SessionState, SessionStatus, StateSnapshot,
};
pub use usage::{
    AlertSettings, UsageAlert, UsageAlertKind, UsageSnapshot, UsageTracker, UsageWindow,
};

#[cfg(test)]
pub(crate) mod test_support {
    use std::path::PathBuf;

    /// Create a unique scratch directory inside the workspace `target` folder.
    /// The OS temp directory is not always writable in sandboxed environments.
    pub fn temp_dir(name: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("{name}-{}", uuid::Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).expect("create test dir");
        dir
    }
}
