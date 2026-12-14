//! SQLite persistence for sessions, resolved requests, usage snapshots,
//! alert state and settings. Uses the bundled SQLite amalgamation.

use crate::state::{ResolvedRecord, Session, SessionState};
use crate::usage::{AlertKey, AlertSettings, UsageSnapshot, WindowAlertState};
use rusqlite::{params, OptionalExtension};
use std::collections::BTreeMap;
use std::path::Path;
use thiserror::Error;

const SCHEMA_VERSION: i64 = 1;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("serialization error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("unsupported state schema version {0}")]
    SchemaVersion(i64),
}

pub struct Store {
    conn: rusqlite::Connection,
}

impl Store {
    /// Open (creating if needed) a file-backed store.
    pub fn open(path: &Path) -> Result<Self, StoreError> {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let conn = rusqlite::Connection::open(path)?;
        Self::from_conn(conn)
    }

    /// Open an in-memory store (tests, ephemeral mode).
    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = rusqlite::Connection::open_in_memory()?;
        Self::from_conn(conn)
    }

    fn from_conn(conn: rusqlite::Connection) -> Result<Self, StoreError> {
        conn.busy_timeout(std::time::Duration::from_secs(2))?;
        let _: String = conn.query_row("PRAGMA journal_mode=WAL", [], |row| row.get(0)).unwrap_or_default();
        conn.execute_batch("PRAGMA synchronous=NORMAL; PRAGMA foreign_keys=ON;")?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS sessions (
                id TEXT PRIMARY KEY,
                agent TEXT NOT NULL,
                status TEXT NOT NULL,
                updated_at INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS resolved_requests (
                request_id TEXT PRIMARY KEY,
                session_id TEXT NOT NULL,
                kind TEXT NOT NULL,
                decision TEXT NOT NULL,
                resolved_at INTEGER NOT NULL,
                data TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS usage_snapshots (
                provider TEXT NOT NULL,
                account TEXT NOT NULL,
                fetched_at INTEGER NOT NULL,
                data TEXT NOT NULL,
                PRIMARY KEY (provider, account)
            );
            CREATE TABLE IF NOT EXISTS alert_states (
                provider TEXT NOT NULL,
                account TEXT NOT NULL,
                window_label TEXT NOT NULL,
                data TEXT NOT NULL,
                PRIMARY KEY (provider, account, window_label)
            );
            CREATE TABLE IF NOT EXISTS settings (
                key TEXT PRIMARY KEY,
                value TEXT NOT NULL
            );
            "#,
        )?;
        let existing: Option<String> = conn
            .query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |row| row.get(0))
            .optional()?;
        match existing {
            Some(v) => {
                let version: i64 = v.parse().unwrap_or(-1);
                if version > SCHEMA_VERSION {
                    return Err(StoreError::SchemaVersion(version));
                }
            }
            None => {
                conn.execute(
                    "INSERT INTO meta (key, value) VALUES ('schema_version', ?1)",
                    params![SCHEMA_VERSION.to_string()],
                )?;
            }
        }
        Ok(Self { conn })
    }

    /// Replace the persisted session state with the in-memory snapshot.
    pub fn save_state(&mut self, state: &SessionState) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM sessions", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO sessions (id, agent, status, updated_at, data) VALUES (?1, ?2, ?3, ?4, ?5)",
            )?;
            for session in state.sessions.values() {
                stmt.execute(params![
                    session.id,
                    session.agent.as_str(),
                    session.status.as_str(),
                    session.updated_at as i64,
                    serde_json::to_string(session)?,
                ])?;
            }
        }
        tx.execute("DELETE FROM resolved_requests", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO resolved_requests (request_id, session_id, kind, decision, resolved_at, data) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?;
            for record in state.resolved.values() {
                stmt.execute(params![
                    record.request_id,
                    record.session_id,
                    record.kind.as_str(),
                    record.decision.as_str(),
                    record.resolved_at as i64,
                    serde_json::to_string(record)?,
                ])?;
            }
        }
        tx.execute(
            "INSERT INTO meta (key, value) VALUES ('state_revision', ?1) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![state.revision.to_string()],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Load the persisted session state (empty when nothing was saved yet).
    pub fn load_state(&self) -> Result<SessionState, StoreError> {
        let mut state = SessionState::new();
        {
            let mut stmt = self.conn.prepare("SELECT data FROM sessions")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                let session: Session = serde_json::from_str(&row?)?;
                state.sessions.insert(session.id.clone(), session);
            }
        }
        {
            let mut stmt = self.conn.prepare("SELECT data FROM resolved_requests")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
            for row in rows {
                let record: ResolvedRecord = serde_json::from_str(&row?)?;
                state.resolved.insert(record.request_id.clone(), record);
            }
        }
        let revision: Option<String> = self
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'state_revision'", [], |row| row.get(0))
            .optional()?;
        state.revision = revision.and_then(|v| v.parse().ok()).unwrap_or(0);
        Ok(state)
    }

    /// Upsert one usage snapshot per provider/account.
    pub fn save_usage_snapshot(&mut self, snapshot: &UsageSnapshot) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO usage_snapshots (provider, account, fetched_at, data) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(provider, account) DO UPDATE SET fetched_at = excluded.fetched_at, data = excluded.data",
            params![
                snapshot.provider,
                snapshot.account,
                snapshot.fetched_at as i64,
                serde_json::to_string(snapshot)?,
            ],
        )?;
        Ok(())
    }

    pub fn load_usage_snapshots(&self) -> Result<Vec<UsageSnapshot>, StoreError> {
        let mut stmt = self.conn.prepare("SELECT data FROM usage_snapshots ORDER BY provider, account")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(serde_json::from_str(&row?)?);
        }
        Ok(out)
    }

    /// Remove usage snapshots whose `fetched_at` is older than `cutoff` (30-day retention).
    pub fn prune_usage_older_than(&mut self, cutoff: u64) -> Result<usize, StoreError> {
        let n = self
            .conn
            .execute("DELETE FROM usage_snapshots WHERE fetched_at < ?1", params![cutoff as i64])?;
        Ok(n)
    }

    /// Persist alert settings and fired-tier memory.
    pub fn save_usage_state(
        &mut self,
        settings: &AlertSettings,
        states: &BTreeMap<AlertKey, WindowAlertState>,
    ) -> Result<(), StoreError> {
        let tx = self.conn.transaction()?;
        tx.execute("DELETE FROM alert_states", [])?;
        {
            let mut stmt = tx.prepare(
                "INSERT INTO alert_states (provider, account, window_label, data) VALUES (?1, ?2, ?3, ?4)",
            )?;
            for (key, state) in states {
                stmt.execute(params![
                    key.provider,
                    key.account,
                    key.window,
                    serde_json::to_string(state)?
                ])?;
            }
        }
        tx.execute(
            "INSERT INTO settings (key, value) VALUES ('usage_alerts', ?1)
             ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![serde_json::to_string(settings)?],
        )?;
        tx.commit()?;
        Ok(())
    }

    pub fn load_usage_state(
        &self,
    ) -> Result<(AlertSettings, BTreeMap<AlertKey, WindowAlertState>), StoreError> {
        let settings: AlertSettings = match self.get_setting("usage_alerts")? {
            Some(raw) => serde_json::from_str(&raw).unwrap_or_default(),
            None => AlertSettings::default(),
        };
        let mut states = BTreeMap::new();
        let mut stmt = self
            .conn
            .prepare("SELECT provider, account, window_label, data FROM alert_states")?;
        let rows = stmt.query_map([], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?))
        })?;
        for row in rows {
            let (provider, account, window, data) = row?;
            let state: WindowAlertState = serde_json::from_str(&data)?;
            states.insert(AlertKey { provider, account, window }, state);
        }
        Ok((settings, states))
    }

    pub fn set_setting(&self, key: &str, value: &str) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO settings (key, value) VALUES (?1, ?2) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            params![key, value],
        )?;
        Ok(())
    }

    pub fn get_setting(&self, key: &str) -> Result<Option<String>, StoreError> {
        Ok(self
            .conn
            .query_row("SELECT value FROM settings WHERE key = ?1", params![key], |row| row.get(0))
            .optional()?)
    }

    pub fn delete_setting(&self, key: &str) -> Result<(), StoreError> {
        self.conn.execute("DELETE FROM settings WHERE key = ?1", params![key])?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{now_ms, AgentSource, Event, EventKind};
    use crate::state::ReducerConfig;
    use crate::usage::{AlertKey, WindowAlertState};

    fn sample_state() -> SessionState {
        let mut state = SessionState::new();
        let mut ev = Event::new(AgentSource::Dsh, EventKind::SessionStart, "s1");
        ev.title = Some("Persisted session".into());
        ev.cwd = Some("C:/repo/app".into());
        state.apply(&ev, 1_000, &ReducerConfig::default());
        let mut req = Event::new(AgentSource::Dsh, EventKind::ApprovalRequest, "s1");
        req.request_id = Some("r1".into());
        state.apply(&req, 1_001, &ReducerConfig::default());
        let mut req2 = Event::new(AgentSource::Dsh, EventKind::Plan, "s1");
        req2.request_id = Some("r2".into());
        req2.text = Some("plan body".into());
        state.apply(&req2, 1_002, &ReducerConfig::default());
        state.decide(&crate::protocol::Decision::new("r2", crate::protocol::DecisionKind::AllowOnce), 1_003);
        state
    }

    #[test]
    fn save_and_load_roundtrip() {
        let mut store = Store::open_in_memory().unwrap();
        let state = sample_state();
        store.save_state(&state).unwrap();
        let loaded = store.load_state().unwrap();
        assert_eq!(loaded.sessions.len(), 1);
        let s = loaded.session("s1").unwrap();
        assert_eq!(s.title.as_deref(), Some("Persisted session"));
        assert_eq!(s.pending.len(), 1);
        assert_eq!(s.pending[0].id, "r1");
        assert_eq!(loaded.resolved.len(), 1);
        assert_eq!(loaded.resolved.get("r2").unwrap().decision, crate::protocol::DecisionKind::AllowOnce);
        assert_eq!(loaded.revision, state.revision);
    }

    #[test]
    fn saving_replaces_removed_sessions() {
        let mut store = Store::open_in_memory().unwrap();
        let mut state = sample_state();
        store.save_state(&state).unwrap();
        state.dismiss("s1");
        store.save_state(&state).unwrap();
        let loaded = store.load_state().unwrap();
        assert!(loaded.sessions.is_empty());
        assert_eq!(loaded.resolved.len(), 1);
    }

    #[test]
    fn empty_store_loads_empty_state() {
        let store = Store::open_in_memory().unwrap();
        let loaded = store.load_state().unwrap();
        assert!(loaded.sessions.is_empty());
        assert!(loaded.resolved.is_empty());
        assert_eq!(loaded.revision, 0);
    }

    #[test]
    fn file_backed_store_survives_reopen() {
        let dir = crate::test_support::temp_dir("winisland-test");
        let path = dir.join("nested").join("state.db");
        {
            let mut store = Store::open(&path).unwrap();
            store.save_state(&sample_state()).unwrap();
        }
        assert!(path.exists());
        let store = Store::open(&path).unwrap();
        let loaded = store.load_state().unwrap();
        assert_eq!(loaded.sessions.len(), 1);
    }

    #[test]
    fn usage_snapshots_roundtrip_and_prune() {
        let mut store = Store::open_in_memory().unwrap();
        let snap = UsageSnapshot {
            provider: "codex".into(),
            account: "me@example.com".into(),
            plan: Some("plus".into()),
            windows: vec![crate::usage::UsageWindow {
                label: "5h".into(),
                used_percent: Some(42.0),
                resets_at: Some(9_999),
                detail: None,
            }],
            fetched_at: 5_000,
            ttl_ms: 120_000,
            source: Some("rollout".into()),
        };
        store.save_usage_snapshot(&snap).unwrap();
        // Upsert newer value for the same provider/account.
        let mut newer = snap.clone();
        newer.windows[0].used_percent = Some(55.0);
        newer.fetched_at = 50_000;
        store.save_usage_snapshot(&newer).unwrap();
        let loaded = store.load_usage_snapshots().unwrap();
        assert_eq!(loaded.len(), 1);
        assert_eq!(loaded[0].windows[0].used_percent, Some(55.0));
        assert_eq!(store.prune_usage_older_than(10_000).unwrap(), 0);
        assert_eq!(store.prune_usage_older_than(50_001).unwrap(), 1);
        assert!(store.load_usage_snapshots().unwrap().is_empty());
    }

    #[test]
    fn usage_state_roundtrip() {
        let mut store = Store::open_in_memory().unwrap();
        let mut settings = AlertSettings::default();
        settings.set_thresholds(&[70, 80, 90]);
        let mut states = BTreeMap::new();
        states.insert(
            AlertKey { provider: "codex".into(), account: "a".into(), window: "5h".into() },
            WindowAlertState { resets_at: Some(123), last_percent: Some(91.0), fired: vec![80, 90] },
        );
        store.save_usage_state(&settings, &states).unwrap();
        let (loaded_settings, loaded_states) = store.load_usage_state().unwrap();
        assert_eq!(loaded_settings.thresholds, vec![70, 80, 90]);
        assert_eq!(loaded_states.len(), 1);
        let key = AlertKey { provider: "codex".into(), account: "a".into(), window: "5h".into() };
        assert_eq!(loaded_states[&key].fired, vec![80, 90]);
        // Default when nothing stored.
        let empty = Store::open_in_memory().unwrap();
        let (s, st) = empty.load_usage_state().unwrap();
        assert_eq!(s.thresholds, vec![80]);
        assert!(st.is_empty());
    }

    #[test]
    fn settings_kv_roundtrip() {
        let store = Store::open_in_memory().unwrap();
        assert_eq!(store.get_setting("theme").unwrap(), None);
        store.set_setting("theme", "\"dark\"").unwrap();
        assert_eq!(store.get_setting("theme").unwrap().as_deref(), Some("\"dark\""));
        store.set_setting("theme", "\"light\"").unwrap();
        assert_eq!(store.get_setting("theme").unwrap().as_deref(), Some("\"light\""));
        store.delete_setting("theme").unwrap();
        assert_eq!(store.get_setting("theme").unwrap(), None);
    }

    #[test]
    fn schema_version_is_recorded() {
        let store = Store::open_in_memory().unwrap();
        let v: String = store
            .conn
            .query_row("SELECT value FROM meta WHERE key = 'schema_version'", [], |r| r.get(0))
            .unwrap();
        assert_eq!(v, "1");
        let _ = now_ms();
    }
}
