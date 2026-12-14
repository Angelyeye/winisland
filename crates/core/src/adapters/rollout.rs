//! Read-only parser for Codex rollout transcripts (`$CODEX_HOME/sessions/**/rollout-*.jsonl`).
//!
//! Observed format (Codex 0.177.x, Codex Desktop / CLI 2026-12):
//! * `{"type":"session_meta","payload":{id,session_id,cwd,originator,cli_version,source,...}}`
//! * `{"type":"turn_context","payload":{model,effort,cwd,turn_id,...}}`
//! * `{"type":"event_msg","payload":{"type":"token_count","info":{...},"rate_limits":{primary:{used_percent,window_minutes,resets_at},secondary:{...},plan_type,"credits":...}}}`
//!
//! `resets_at` is in Unix seconds. Subagent rollouts (`source` is an object)
//! are ignored so their (usually empty) limits never shadow the main account.

use crate::usage::{UsageSnapshot, UsageWindow};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// Rollout files older than this are ignored (no point scanning weeks of logs).
pub const MAX_ROLLOUT_AGE_MS: u64 = 8 * 24 * 60 * 60 * 1000;
/// Refuse to load absurdly large transcripts in one piece.
pub const MAX_ROLLOUT_BYTES: u64 = 64 * 1024 * 1024;
/// How many of the newest rollout files we are willing to read.
pub const MAX_ROLLOUT_FILES: usize = 32;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RolloutUsage {
    pub snapshot: UsageSnapshot,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub cli_version: Option<String>,
    #[serde(default)]
    pub originator: Option<String>,
    #[serde(default)]
    pub event_ts: Option<String>,
}

/// Human label for a rate-limit window given its length in minutes.
pub fn window_label(minutes: u64) -> String {
    if minutes == 0 {
        "window".to_string()
    } else if minutes.is_multiple_of(1440) {
        format!("{}d", minutes / 1440)
    } else if minutes.is_multiple_of(60) {
        format!("{}h", minutes / 60)
    } else {
        format!("{minutes}m")
    }
}

fn plan_label(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "plus" => "Plus".to_string(),
        "pro" => "Pro".to_string(),
        "team" => "Team".to_string(),
        "business" => "Business".to_string(),
        "enterprise" => "Enterprise".to_string(),
        "free" => "Free".to_string(),
        "edu" | "education" => "Education".to_string(),
        other => {
            let mut chars = other.chars();
            match chars.next() {
                Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
                None => "Codex".to_string(),
            }
        }
    }
}

/// Convert a Codex `rate_limits` payload into a WinIsland usage snapshot.
pub fn usage_snapshot_from_rate_limits(rate_limits: &Value, fetched_at: u64) -> Option<UsageSnapshot> {
    let obj = rate_limits.as_object()?;
    let mut windows = Vec::new();
    for (key, default_minutes) in [("primary", 300u64), ("secondary", 10_080u64)] {
        let Some(window) = obj.get(key).and_then(Value::as_object) else { continue };
        let used = window.get("used_percent").and_then(Value::as_f64);
        let Some(used) = used.filter(|value| value.is_finite()) else { continue };
        let minutes = window.get("window_minutes").and_then(Value::as_u64).unwrap_or(default_minutes);
        let resets_at = window
            .get("resets_at")
            .and_then(Value::as_u64)
            .map(|seconds| seconds.saturating_mul(1000))
            .filter(|ms| *ms > 0);
        windows.push(UsageWindow {
            label: window_label(minutes),
            used_percent: Some(used),
            resets_at,
            detail: None,
        });
    }
    if windows.is_empty() {
        return None;
    }
    let plan = obj
        .get("plan_type")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(plan_label);
    Some(UsageSnapshot {
        provider: "codex".to_string(),
        account: "default".to_string(),
        plan,
        windows,
        fetched_at,
        ttl_ms: 60_000,
        source: Some("rollout".to_string()),
    })
}

/// Parse one rollout transcript, returning the **last** usable `token_count`
/// snapshot plus a little session metadata. Returns `None` for subagent
/// transcripts, malformed input or files without rate limits.
pub fn parse_rollout_usage(content: &str, fetched_at: u64) -> Option<RolloutUsage> {
    let mut session_id: Option<String> = None;
    let mut cwd: Option<String> = None;
    let mut model: Option<String> = None;
    let mut cli_version: Option<String> = None;
    let mut originator: Option<String> = None;
    let mut is_subagent = false;
    let mut snapshot: Option<UsageSnapshot> = None;
    let mut event_ts: Option<String> = None;

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(line) else { continue };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "session_meta" => {
                let Some(payload) = value.get("payload") else { continue };
                if payload.get("source").map(Value::is_object).unwrap_or(false) {
                    is_subagent = true;
                }
                session_id = payload
                    .get("id")
                    .or_else(|| payload.get("session_id"))
                    .and_then(Value::as_str)
                    .map(str::to_string)
                    .or(session_id);
                cwd = payload.get("cwd").and_then(Value::as_str).map(str::to_string).or(cwd);
                cli_version = payload.get("cli_version").and_then(Value::as_str).map(str::to_string).or(cli_version);
                originator = payload.get("originator").and_then(Value::as_str).map(str::to_string).or(originator);
            }
            "turn_context" => {
                if let Some(m) = value.pointer("/payload/model").and_then(Value::as_str) {
                    model = Some(m.to_string());
                }
                if let Some(c) = value.pointer("/payload/cwd").and_then(Value::as_str) {
                    cwd = Some(c.to_string());
                }
            }
            "event_msg" => {
                let Some(payload) = value.get("payload") else { continue };
                if payload.get("type").and_then(Value::as_str) != Some("token_count") {
                    continue;
                }
                let Some(rate_limits) = payload.get("rate_limits").filter(|value| value.is_object()) else { continue };
                if let Some(snap) = usage_snapshot_from_rate_limits(rate_limits, fetched_at) {
                    snapshot = Some(snap);
                    event_ts = value.get("timestamp").and_then(Value::as_str).map(str::to_string);
                }
            }
            _ => {}
        }
    }
    if is_subagent {
        return None;
    }
    let snapshot = snapshot?;
    Some(RolloutUsage { snapshot, session_id, cwd, model, cli_version, originator, event_ts })
}

/// Read one rollout file (size-capped) and extract its usage snapshot.
pub fn rollout_usage_from_file(path: &Path, fetched_at: u64) -> Option<RolloutUsage> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_ROLLOUT_BYTES {
        return None;
    }
    let content = std::fs::read_to_string(path).ok()?;
    parse_rollout_usage(&content, fetched_at)
}

fn collect_rollout_files(dir: &Path, out: &mut Vec<(u64, PathBuf)>, depth: u32) {
    if depth > 6 || out.len() > 4000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(file_type) = entry.file_type() else { continue };
        if file_type.is_dir() {
            collect_rollout_files(&path, out, depth + 1);
        } else if file_type.is_file() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with("rollout-") && name.ends_with(".jsonl") {
                if let Ok(modified) = entry.metadata().and_then(|m| m.modified()) {
                    let ms = modified.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
                    out.push((ms, path));
                }
            }
        }
    }
}

/// Scan the newest Codex rollout transcripts for the freshest rate-limit snapshot.
pub fn latest_codex_usage(codex_home: &Path, now: u64) -> Option<UsageSnapshot> {
    let sessions = codex_home.join("sessions");
    if !sessions.is_dir() {
        return None;
    }
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    collect_rollout_files(&sessions, &mut files, 0);
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (modified_ms, path) in files.into_iter().take(MAX_ROLLOUT_FILES) {
        if now.saturating_sub(modified_ms) > MAX_ROLLOUT_AGE_MS {
            break;
        }
        if let Some(usage) = rollout_usage_from_file(&path, now) {
            return Some(usage.snapshot);
        }
    }
    None
}

/// Find the newest regular (non-subagent) schedule/reset information too:
/// returns the full parsed usage with metadata, used by diagnostics.
pub fn latest_codex_rollout_usage(codex_home: &Path, now: u64) -> Option<RolloutUsage> {
    let sessions = codex_home.join("sessions");
    let mut files: Vec<(u64, PathBuf)> = Vec::new();
    collect_rollout_files(&sessions, &mut files, 0);
    files.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));
    for (modified_ms, path) in files.into_iter().take(MAX_ROLLOUT_FILES) {
        if now.saturating_sub(modified_ms) > MAX_ROLLOUT_AGE_MS {
            break;
        }
        if let Some(usage) = rollout_usage_from_file(&path, now) {
            return Some(usage);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    const META: &str = r#"{"timestamp":"2026-12-14T14:50:46.687Z","ordinal":0,"type":"session_meta","payload":{"id":"01a27508-e3c1-7510-9510-3e82940faaf7","session_id":"01a27508-e3c1-7510-9510-3e82940faaf7","cwd":"C:\\work\\app","originator":"Codex Desktop","cli_version":"0.177.4","source":"vscode","model_provider":"openai"}}"#;
    const TURN: &str = r#"{"timestamp":"2026-12-14T14:50:47.000Z","type":"turn_context","payload":{"model":"gpt-6.3-astra","effort":"high","cwd":"C:\\work\\app"}}"#;
    const PROMPT: &str = r#"{"timestamp":"2026-12-14T14:50:47.500Z","type":"event_msg","payload":{"type":"task_started"}}"#;

    fn token_line(primary: f64, secondary: f64, plan: Option<&str>, resets_primary: u64, resets_secondary: u64) -> String {
        serde_json::json!({
            "timestamp": "2026-12-14T14:50:56.470Z",
            "type": "event_msg",
            "payload": {
                "type": "token_count",
                "info": { "total_token_usage": { "input_tokens": 28589, "output_tokens": 47, "total_tokens": 28636 } },
                "rate_limits": {
                    "limit_id": "codex",
                    "primary": { "used_percent": primary, "window_minutes": 300, "resets_at": resets_primary },
                    "secondary": { "used_percent": secondary, "window_minutes": 10080, "resets_at": resets_secondary },
                    "credits": { "has_credits": false, "balance": "0" },
                    "plan_type": plan
                }
            }
        })
        .to_string()
    }

    #[test]
    fn window_labels_are_human_readable() {
        assert_eq!(window_label(300), "5h");
        assert_eq!(window_label(10_080), "7d");
        assert_eq!(window_label(60), "1h");
        assert_eq!(window_label(1440), "1d");
        assert_eq!(window_label(90), "90m");
        assert_eq!(window_label(0), "window");
    }

    #[test]
    fn parses_real_shaped_rollout() {
        let content = format!("{META}\n{TURN}\n{PROMPT}\n{}\n{}\n", token_line(67.0, 26.0, Some("plus"), 1_797_271_602, 1_797_702_784), token_line(68.0, 27.0, Some("plus"), 1_797_271_602, 1_797_702_784));
        let parsed = parse_rollout_usage(&content, 1_000).unwrap();
        assert_eq!(parsed.session_id.as_deref(), Some("01a27508-e3c1-7510-9510-3e82940faaf7"));
        assert_eq!(parsed.cwd.as_deref(), Some("C:\\work\\app"));
        assert_eq!(parsed.model.as_deref(), Some("gpt-6.3-astra"));
        assert_eq!(parsed.cli_version.as_deref(), Some("0.177.4"));
        assert_eq!(parsed.originator.as_deref(), Some("Codex Desktop"));
        assert_eq!(parsed.event_ts.as_deref(), Some("2026-12-14T14:50:56.470Z"));
        let snap = parsed.snapshot;
        assert_eq!(snap.provider, "codex");
        assert_eq!(snap.account, "default");
        assert_eq!(snap.plan.as_deref(), Some("Plus"));
        assert_eq!(snap.source.as_deref(), Some("rollout"));
        assert_eq!(snap.fetched_at, 1_000);
        assert_eq!(snap.windows.len(), 2);
        // Last token_count wins (68 / 27).
        assert_eq!(snap.windows[0].label, "5h");
        assert_eq!(snap.windows[0].used_percent, Some(68.0));
        assert_eq!(snap.windows[0].resets_at, Some(1_797_271_602_000));
        assert_eq!(snap.windows[1].label, "7d");
        assert_eq!(snap.windows[1].used_percent, Some(27.0));
        assert_eq!(snap.windows[1].resets_at, Some(1_797_702_784_000));
    }

    #[test]
    fn skips_subagent_rollouts() {
        let subagent_meta = r#"{"type":"session_meta","payload":{"id":"sub","cwd":"C:\\work","source":{"subagent":{"other":"guardian"}}}}"#;
        let content = format!("{subagent_meta}\n{}\n", token_line(29.0, 20.0, None, 100, 200));
        assert!(parse_rollout_usage(&content, 1).is_none());
    }

    #[test]
    fn malformed_lines_and_missing_rate_limits_are_tolerated() {
        let content = format!(
            "not json\n\n{{\"broken\":\n{META}\n{{\"type\":\"event_msg\",\"payload\":{{\"type\":\"token_count\",\"info\":{{}}}}}}\n{}\n",
            token_line(85.0, 60.0, None, 10, 20)
        );
        let parsed = parse_rollout_usage(&content, 5).unwrap();
        assert_eq!(parsed.snapshot.plan, None);
        assert_eq!(parsed.snapshot.windows[0].used_percent, Some(85.0));
        // No rate limits at all → None.
        assert!(parse_rollout_usage(&format!("{META}\n{PROMPT}"), 5).is_none());
        assert!(parse_rollout_usage("", 5).is_none());
    }

    #[test]
    fn rate_limit_edge_values() {
        // Only primary present; zero reset timestamp becomes None.
        let rl = serde_json::json!({ "primary": { "used_percent": 42.5, "window_minutes": 300, "resets_at": 0 } });
        let snap = usage_snapshot_from_rate_limits(&rl, 1).unwrap();
        assert_eq!(snap.windows.len(), 1);
        assert_eq!(snap.windows[0].used_percent, Some(42.5));
        assert_eq!(snap.windows[0].resets_at, None);
        assert_eq!(snap.plan, None);
        // Missing percent → empty → None.
        assert!(usage_snapshot_from_rate_limits(&serde_json::json!({ "primary": { "window_minutes": 300 } }), 1).is_none());
        assert!(usage_snapshot_from_rate_limits(&serde_json::json!(null), 1).is_none());
        // Plan labels.
        for (raw, expected) in [("plus", "Plus"), ("pro", "Pro"), ("team", "Team"), ("free", "Free"), ("edu", "Education"), ("weird", "Weird")] {
            let line = token_line(1.0, 2.0, Some(raw), 10, 20);
            let parsed = parse_rollout_usage(&format!("{META}\n{line}"), 1).unwrap();
            assert_eq!(parsed.snapshot.plan.as_deref(), Some(expected));
        }
        // Zero percent is still a valid window.
        let zero = usage_snapshot_from_rate_limits(&serde_json::json!({ "primary": { "used_percent": 0.0 } }), 1).unwrap();
        assert_eq!(zero.windows[0].used_percent, Some(0.0));
    }

    #[test]
    fn latest_codex_usage_prefers_newest_regular_rollout() {
        let dir = crate::test_support::temp_dir("rollout-scan");
        let older = dir.join("sessions").join("2026").join("12").join("13");
        let newer = dir.join("sessions").join("2026").join("12").join("14");
        std::fs::create_dir_all(&older).unwrap();
        std::fs::create_dir_all(&newer).unwrap();
        let old_file = older.join("rollout-old.jsonl");
        let sub_file = newer.join("rollout-subagent.jsonl");
        let main_file = newer.join("rollout-main.jsonl");
        std::fs::write(&old_file, format!("{META}\n{}\n", token_line(10.0, 20.0, Some("plus"), 10, 20))).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        let sub_meta = r#"{"type":"session_meta","payload":{"id":"sub","source":{"subagent":{"other":"guardian"}}}}"#;
        std::fs::write(&sub_file, format!("{sub_meta}\n{}\n", token_line(29.0, 20.0, None, 10, 20))).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(25));
        std::fs::write(&main_file, format!("{META}\n{}\n", token_line(70.0, 30.0, Some("plus"), 10, 20))).unwrap();
        // Also write an unrelated file that must be ignored.
        std::fs::write(newer.join("notes.txt"), "hello").unwrap();
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let snap = latest_codex_usage(&dir, now).unwrap();
        assert_eq!(snap.windows[0].used_percent, Some(70.0));
        assert_eq!(snap.plan.as_deref(), Some("Plus"));
        // Missing sessions dir → None.
        let empty = crate::test_support::temp_dir("rollout-empty");
        assert!(latest_codex_usage(&empty, now).is_none());
    }

    #[test]
    fn fresh_scan_still_returns_newest_rollout() {
        let dir = crate::test_support::temp_dir("rollout-fresh");
        let day = dir.join("sessions").join("2026").join("12").join("14");
        std::fs::create_dir_all(&day).unwrap();
        std::fs::write(day.join("rollout-x.jsonl"), format!("{META}\n{}\n", token_line(12.0, 34.0, Some("plus"), 100, 200))).unwrap();
        let now = std::time::SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_millis() as u64;
        let parsed = latest_codex_rollout_usage(&dir, now).unwrap();
        assert_eq!(parsed.snapshot.windows[1].used_percent, Some(34.0));
        assert_eq!(parsed.session_id.as_deref(), Some("01a27508-e3c1-7510-9510-3e82940faaf7"));
    }
}
