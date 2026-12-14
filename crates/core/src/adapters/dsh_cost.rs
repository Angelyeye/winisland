//! DeepSeek Harness usage/cost adapter.
//!
//! The DSH cost-tracker plugin keeps its ledger at
//! `$DSH_HOME/storages/cost-tracker-records.json` (default `~/.dsh`). The file
//! is a JSON object whose `details` array carries one record per model call:
//! `{ ts, provider, model, sessionId, purpose, cost, estimated, tokens:
//! { input, output, cacheRead, cacheWrite, reasoning }, ... }`. Rollups and
//! other keys are ignored. We read it strictly read-only and never upload it.
//!
//! WinIsland presents rolling 24-hour and 7-day spend/token totals. Costs are
//! already computed by DSH in CNY, so no price table is needed here. Alerts
//! stay quiet for these raw-spend windows because `used_percent` is `None`.

use crate::usage::{UsageSnapshot, UsageWindow};
use serde::Deserialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Deserialize, Default)]
struct TokenCounts {
    #[serde(default)]
    input: u64,
    #[serde(default)]
    output: u64,
    #[serde(default, rename = "cacheRead")]
    cache_read: u64,
    #[serde(default, rename = "cacheWrite")]
    cache_write: u64,
}

impl TokenCounts {
    fn total(&self) -> u64 {
        self.input
            .saturating_add(self.output)
            .saturating_add(self.cache_read)
            .saturating_add(self.cache_write)
    }
}

#[derive(Debug, Clone, Deserialize, Default)]
struct CostRecord {
    #[serde(default)]
    ts: u64,
    #[serde(default)]
    cost: f64,
    #[serde(default)]
    tokens: TokenCounts,
}

#[derive(Debug, Clone, Deserialize, Default)]
struct RecordsFile {
    #[serde(default)]
    details: Vec<CostRecord>,
}

const HOUR_MS: u64 = 3_600_000;
const DAY_MS: u64 = 24 * HOUR_MS;
/// Tolerate small clock skew between the ledger writer and this process.
const FUTURE_SKEW_MS: u64 = 5 * 60_000;

#[derive(Debug, Default)]
struct Bucket {
    cost: f64,
    tokens: u64,
    calls: u64,
}

impl Bucket {
    fn add(&mut self, record: &CostRecord) {
        if record.cost.is_finite() && record.cost > 0.0 {
            self.cost += record.cost;
        }
        self.tokens = self.tokens.saturating_add(record.tokens.total());
        self.calls += 1;
    }

    fn detail(&self) -> String {
        let calls = if self.calls == 1 { "1 call".to_string() } else { format!("{} calls", self.calls) };
        format!("{} · {} · {calls}", format_cost(self.cost), format_tokens(self.tokens))
    }
}

fn format_cost(cost: f64) -> String {
    if !cost.is_finite() || cost <= 0.0 {
        "¥0".to_string()
    } else if cost >= 100.0 {
        format!("¥{cost:.1}")
    } else if cost >= 1.0 {
        format!("¥{cost:.2}")
    } else {
        format!("¥{cost:.4}")
    }
}

fn format_tokens(tokens: u64) -> String {
    if tokens >= 1_000_000 {
        format!("{:.2}M tok", tokens as f64 / 1_000_000.0)
    } else if tokens >= 1_000 {
        format!("{:.1}k tok", tokens as f64 / 1_000.0)
    } else {
        format!("{tokens} tok")
    }
}

/// `$DSH_HOME` when set, else `%USERPROFILE%\.dsh` (`$HOME/.dsh` elsewhere).
pub fn default_dsh_home() -> PathBuf {
    if let Ok(custom) = std::env::var("DSH_HOME") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    let profile = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    PathBuf::from(profile).join(".dsh")
}

pub fn dsh_cost_records_path(dsh_home: &Path) -> PathBuf {
    dsh_home.join("storages").join("cost-tracker-records.json")
}

/// Parse a cost-tracker records document and build a usage snapshot.
pub fn parse_dsh_cost(raw: &str, now_ms: u64) -> Option<UsageSnapshot> {
    let parsed: RecordsFile = serde_json::from_str(raw).ok()?;
    if parsed.details.is_empty() {
        return None;
    }
    let upper = now_ms.saturating_add(FUTURE_SKEW_MS);
    let day_ago = now_ms.saturating_sub(DAY_MS);
    let week_ago = now_ms.saturating_sub(7 * DAY_MS);
    let mut day = Bucket::default();
    let mut week = Bucket::default();
    for record in &parsed.details {
        if record.ts == 0 || record.ts > upper {
            continue;
        }
        if record.ts >= week_ago {
            week.add(record);
        }
        if record.ts >= day_ago {
            day.add(record);
        }
    }
    Some(UsageSnapshot {
        provider: "dsh".to_string(),
        account: "local".to_string(),
        plan: None,
        windows: vec![
            UsageWindow {
                label: "24h".to_string(),
                used_percent: None,
                resets_at: None,
                detail: Some(day.detail()),
            },
            UsageWindow {
                label: "7d".to_string(),
                used_percent: None,
                resets_at: None,
                detail: Some(week.detail()),
            },
        ],
        fetched_at: now_ms,
        ttl_ms: 60_000,
        source: Some("dsh-cost-tracker".to_string()),
    })
}

/// Read the DSH cost-tracker ledger from disk (missing/corrupt → `None`).
pub fn read_dsh_cost(path: &Path, now_ms: u64) -> Option<UsageSnapshot> {
    let raw = std::fs::read_to_string(path).ok()?;
    parse_dsh_cost(&raw, now_ms)
}

/// Convenience: locate the ledger inside `dsh_home` and parse it.
pub fn latest_dsh_usage(dsh_home: &Path, now_ms: u64) -> Option<UsageSnapshot> {
    read_dsh_cost(&dsh_cost_records_path(dsh_home), now_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_800_000_000_000;

    fn record(ts: u64, cost: f64, input: u64, output: u64, cache_read: u64) -> String {
        format!(
            r#"{{"ts":{ts},"provider":"deepseek-account","model":"deepseek-flash","purpose":"","cost":{cost},"estimated":false,"tokens":{{"input":{input},"output":{output},"cacheRead":{cache_read},"cacheWrite":0,"reasoning":0}},"subscription":false,"seq":1}}"#
        )
    }

    fn ledger(records: &[String]) -> String {
        format!(r#"{{"v":2,"seq":9,"resetEpoch":0,"details":[{}],"rollups":[{{"ignored":true}}]}}"#, records.join(","))
    }

    #[test]
    fn sums_rolling_24h_and_7d_windows() {
        let raw = ledger(&[
            record(NOW - HOUR_MS, 0.5, 1000, 200, 5000),
            record(NOW - 20 * HOUR_MS, 0.25, 500, 100, 0),
            record(NOW - 3 * DAY_MS, 2.0, 10000, 2000, 30000),
            record(NOW - 20 * DAY_MS, 99.0, 999999, 1, 0),
        ]);
        let snap = parse_dsh_cost(&raw, NOW).unwrap();
        assert_eq!(snap.provider, "dsh");
        assert_eq!(snap.account, "local");
        assert_eq!(snap.source.as_deref(), Some("dsh-cost-tracker"));
        assert_eq!(snap.fetched_at, NOW);
        assert_eq!(snap.windows.len(), 2);
        assert_eq!(snap.windows[0].label, "24h");
        assert_eq!(snap.windows[0].used_percent, None);
        assert_eq!(snap.windows[0].resets_at, None);
        let day = snap.windows[0].detail.as_deref().unwrap();
        // 0.75 CNY, 6800 tokens, 2 calls.
        assert_eq!(day, "¥0.7500 · 6.8k tok · 2 calls");
        let week = snap.windows[1].detail.as_deref().unwrap();
        // 2.75 CNY, 48800 tokens, 3 calls.
        assert_eq!(week, "¥2.75 · 48.8k tok · 3 calls");
        assert_eq!(snap.windows[1].label, "7d");
        // Raw spend snapshots never drive percentage alerts.
        assert!(snap.windows.iter().all(|window| window.used_percent.is_none()));
    }

    #[test]
    fn empty_windows_are_reported_when_only_older_records_exist() {
        let raw = ledger(&[record(NOW - 40 * DAY_MS, 5.0, 100, 10, 0)]);
        let snap = parse_dsh_cost(&raw, NOW).unwrap();
        assert_eq!(snap.windows[0].detail.as_deref(), Some("¥0 · 0 tok · 0 calls"));
        assert_eq!(snap.windows[1].detail.as_deref(), Some("¥0 · 0 tok · 0 calls"));
    }

    #[test]
    fn singleton_call_grammar_and_millions_formatting() {
        let raw = ledger(&[record(NOW - HOUR_MS, 12.5, 3_000_000, 500_000, 2_000_000)]);
        let snap = parse_dsh_cost(&raw, NOW).unwrap();
        assert_eq!(snap.windows[0].detail.as_deref(), Some("¥12.50 · 5.50M tok · 1 call"));
        assert_eq!(format_cost(0.0), "¥0");
        assert_eq!(format_cost(-1.0), "¥0");
        assert_eq!(format_cost(0.0001234), "¥0.0001");
        assert_eq!(format_cost(123.456), "¥123.5");
        assert_eq!(format_tokens(0), "0 tok");
        assert_eq!(format_tokens(999), "999 tok");
        assert_eq!(format_tokens(1000), "1.0k tok");
        assert_eq!(format_tokens(1_000_000), "1.00M tok");
    }

    #[test]
    fn tolerates_skew_ignores_future_garbage_and_rejects_bad_input() {
        let raw = ledger(&[
            record(NOW + 60_000, 1.0, 100, 0, 0),        // within skew → counted
            record(NOW + 2 * HOUR_MS, 50.0, 999, 0, 0),   // far future → ignored
            record(0, 77.0, 999, 0, 0),                   // missing ts → ignored
        ]);
        let snap = parse_dsh_cost(&raw, NOW).unwrap();
        assert_eq!(snap.windows[0].detail.as_deref(), Some("¥1.00 · 100 tok · 1 call"));
        assert!(parse_dsh_cost("{}", NOW).is_none());
        assert!(parse_dsh_cost(r#"{"details":[]}"#, NOW).is_none());
        assert!(parse_dsh_cost("not json", NOW).is_none());
        // Missing optional fields still parse.
        let loose = parse_dsh_cost(r#"{"details":[{"ts":1800000000000}]}"#, NOW);
        assert!(loose.is_some());
    }

    #[test]
    fn reads_from_disk_and_returns_none_when_missing() {
        let dir = crate::test_support::temp_dir("dsh-cost");
        let path = dsh_cost_records_path(&dir);
        assert!(read_dsh_cost(&path, NOW).is_none());
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, ledger(&[record(NOW - HOUR_MS, 1.0, 100, 10, 0)])).unwrap();
        let snap = read_dsh_cost(&path, NOW).unwrap();
        assert_eq!(snap.windows[0].detail.as_deref(), Some("¥1.00 · 110 tok · 1 call"));
        assert!(latest_dsh_usage(&dir, NOW).is_some());
        // Corrupt files are ignored instead of crashing the app.
        std::fs::write(&path, "{broken").unwrap();
        assert!(read_dsh_cost(&path, NOW).is_none());
    }

    #[test]
    fn default_paths_can_be_overridden_with_dsh_home() {
        let old = std::env::var_os("DSH_HOME");
        std::env::set_var("DSH_HOME", r"C:\custom\dsh-home");
        assert_eq!(default_dsh_home(), PathBuf::from(r"C:\custom\dsh-home"));
        assert_eq!(
            dsh_cost_records_path(&default_dsh_home()),
            PathBuf::from(r"C:\custom\dsh-home").join("storages").join("cost-tracker-records.json")
        );
        match old {
            Some(value) => std::env::set_var("DSH_HOME", value),
            None => std::env::remove_var("DSH_HOME"),
        }
    }
}
