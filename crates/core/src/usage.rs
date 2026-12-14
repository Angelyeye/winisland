//! Usage snapshots and the threshold alert state machine.
//!
//! Rules (PRD FR-07-4): default alert at 80 %, up to six user tiers in the
//! 10–95 % range, 100 % always alerts, a reset is reported once, every tier
//! fires at most once per window/account/quota cycle, and nothing is replayed
//! after a restart.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const MAX_THRESHOLDS: usize = 6;
pub const MIN_THRESHOLD: u8 = 10;
pub const MAX_THRESHOLD: u8 = 95;
pub const DEFAULT_THRESHOLD: u8 = 80;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageWindow {
    /// Display label such as `5h`, `7d`, `session`, `credits`.
    pub label: String,
    /// 0–100+ used share. `None` when only raw amounts are known.
    #[serde(default)]
    pub used_percent: Option<f64>,
    /// Unix ms when this window resets.
    #[serde(default)]
    pub resets_at: Option<u64>,
    /// Human readable detail, e.g. "12,340 / 50,000 tokens".
    #[serde(default)]
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageSnapshot {
    /// `codex`, `antigravity`, `dsh`, ...
    pub provider: String,
    /// Account identifier; `default` when the agent exposes only one.
    #[serde(default = "default_account")]
    pub account: String,
    #[serde(default)]
    pub plan: Option<String>,
    #[serde(default)]
    pub windows: Vec<UsageWindow>,
    pub fetched_at: u64,
    #[serde(default = "default_ttl")]
    pub ttl_ms: u64,
    /// `rollout`, `api`, `estimate`, `manual`, ...
    #[serde(default)]
    pub source: Option<String>,
}

fn default_account() -> String {
    "default".to_string()
}

fn default_ttl() -> u64 {
    120_000
}

impl UsageSnapshot {
    /// Whether the snapshot should be presented as stale at `now`.
    pub fn is_stale(&self, now: u64) -> bool {
        now.saturating_sub(self.fetched_at) > self.ttl_ms
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AlertSettings {
    pub enabled: bool,
    /// User tiers in percent (10..=95). 100 % is always included implicitly.
    pub thresholds: Vec<u8>,
    pub notify_on_reset: bool,
}

impl Default for AlertSettings {
    fn default() -> Self {
        Self { enabled: true, thresholds: vec![DEFAULT_THRESHOLD], notify_on_reset: true }
    }
}

impl AlertSettings {
    /// Validate and normalise user thresholds (sorted, deduped, within range).
    pub fn sanitize_thresholds(raw: &[u8]) -> Vec<u8> {
        let mut out: Vec<u8> = raw
            .iter()
            .copied()
            .filter(|t| (MIN_THRESHOLD..=MAX_THRESHOLD).contains(t))
            .collect();
        out.sort_unstable();
        out.dedup();
        out.truncate(MAX_THRESHOLDS);
        out
    }

    pub fn set_thresholds(&mut self, raw: &[u8]) {
        self.thresholds = Self::sanitize_thresholds(raw);
    }
}

/// Stable identity of a quota window on an account.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AlertKey {
    pub provider: String,
    pub account: String,
    pub window: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WindowAlertState {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resets_at: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last_percent: Option<f64>,
    #[serde(default)]
    pub fired: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UsageAlertKind {
    Threshold { percent: u8 },
    Reset,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageAlert {
    pub provider: String,
    pub account: String,
    pub window: String,
    #[serde(flatten)]
    pub kind: UsageAlertKind,
    pub used_percent: f64,
    #[serde(default)]
    pub resets_at: Option<u64>,
    pub at: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct UsageTracker {
    pub settings: AlertSettings,
    #[serde(default, with = "alert_states_serde")]
    pub states: BTreeMap<AlertKey, WindowAlertState>,
}

/// JSON object keys must be strings, so the alert-state map is serialised as
/// a list of `{ key, state }` entries instead.
mod alert_states_serde {
    use super::*;
    use serde::de::Deserialize;
    use serde::ser::Serialize;

    #[derive(Serialize, Deserialize)]
    struct Entry {
        key: AlertKey,
        state: WindowAlertState,
    }

    pub fn serialize<S: serde::Serializer>(
        states: &BTreeMap<AlertKey, WindowAlertState>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let entries: Vec<Entry> = states
            .iter()
            .map(|(key, state)| Entry { key: key.clone(), state: state.clone() })
            .collect();
        entries.serialize(serializer)
    }

    pub fn deserialize<'de, D: serde::Deserializer<'de>>(
        deserializer: D,
    ) -> Result<BTreeMap<AlertKey, WindowAlertState>, D::Error> {
        let entries = Vec::<Entry>::deserialize(deserializer)?;
        Ok(entries.into_iter().map(|entry| (entry.key, entry.state)).collect())
    }
}

impl Default for UsageTracker {
    fn default() -> Self {
        Self { settings: AlertSettings::default(), states: BTreeMap::new() }
    }
}

impl UsageTracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Feed one usage snapshot. Returns the alerts that should be shown now.
    /// Fired tiers and reset notifications are remembered so a restart or a
    /// repeated snapshot never replays them.
    pub fn observe(&mut self, snapshot: &UsageSnapshot, now: u64) -> Vec<UsageAlert> {
        let mut alerts = Vec::new();
        let provider = snapshot.provider.clone();
        let account = snapshot.account.clone();
        for window in &snapshot.windows {
            let Some(percent) = window.used_percent else { continue };
            if !percent.is_finite() {
                continue;
            }
            let key = AlertKey {
                provider: provider.clone(),
                account: account.clone(),
                window: window.label.clone(),
            };
            let entry = self.states.entry(key.clone()).or_default();
            let previous = entry.last_percent;
            let cycle_changed = match previous {
                None => false,
                Some(prev) => {
                    entry.resets_at != window.resets_at || percent + 1.0 < prev
                }
            };
            if cycle_changed {
                entry.fired.clear();
                if self.settings.enabled && self.settings.notify_on_reset {
                    alerts.push(UsageAlert {
                        provider: provider.clone(),
                        account: account.clone(),
                        window: window.label.clone(),
                        kind: UsageAlertKind::Reset,
                        used_percent: percent,
                        resets_at: window.resets_at,
                        at: now,
                    });
                }
            }

            // Determine which thresholds are newly reached.
            let mut crossed: Vec<u8> = Vec::new();
            for tier in &self.settings.thresholds {
                // A tier added after a higher tier already fired in this cycle is
                // not reported retroactively.
                let surpassed = entry.fired.iter().any(|f| f > tier);
                if percent >= *tier as f64 && !entry.fired.contains(tier) && !surpassed {
                    crossed.push(*tier);
                }
            }
            if percent >= 100.0 && !entry.fired.contains(&100) {
                crossed.push(100);
            }
            if let Some(top) = crossed.iter().copied().max() {
                // Mark everything crossed as fired, but only surface the highest tier.
                for c in &crossed {
                    entry.fired.push(*c);
                }
                entry.fired.sort_unstable();
                entry.fired.dedup();
                if self.settings.enabled {
                    alerts.push(UsageAlert {
                        provider: provider.clone(),
                        account: account.clone(),
                        window: window.label.clone(),
                        kind: UsageAlertKind::Threshold { percent: top },
                        used_percent: percent,
                        resets_at: window.resets_at,
                        at: now,
                    });
                }
            } else if self.settings.enabled && cycle_changed && previous == Some(percent) {
                // fallthrough: nothing to add
            }
            entry.last_percent = Some(percent);
            entry.resets_at = window.resets_at;
        }
        alerts
    }

    /// Remember already-reached tiers without producing alerts (used when alerts are paused).
    pub fn mark_reached(&mut self, snapshot: &UsageSnapshot) {
        for window in &snapshot.windows {
            let Some(percent) = window.used_percent else { continue };
            if !percent.is_finite() {
                continue;
            }
            let key = AlertKey {
                provider: snapshot.provider.clone(),
                account: snapshot.account.clone(),
                window: window.label.clone(),
            };
            let entry = self.states.entry(key).or_default();
            let cycle_changed = match entry.last_percent {
                None => false,
                Some(prev) => entry.resets_at != window.resets_at || percent + 1.0 < prev,
            };
            if cycle_changed {
                entry.fired.clear();
            }
            if percent >= 100.0 && !entry.fired.contains(&100) {
                entry.fired.push(100);
            }
            for tier in &self.settings.thresholds {
                if percent >= *tier as f64 && !entry.fired.contains(tier) {
                    entry.fired.push(*tier);
                }
            }
            entry.fired.sort_unstable();
            entry.fired.dedup();
            entry.last_percent = Some(percent);
            entry.resets_at = window.resets_at;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(provider: &str, account: &str, label: &str, percent: f64, resets_at: Option<u64>) -> UsageSnapshot {
        UsageSnapshot {
            provider: provider.into(),
            account: account.into(),
            plan: None,
            windows: vec![UsageWindow {
                label: label.into(),
                used_percent: Some(percent),
                resets_at,
                detail: None,
            }],
            fetched_at: 1,
            ttl_ms: 120_000,
            source: Some("test".into()),
        }
    }

    fn threshold(alert: &UsageAlert) -> Option<u8> {
        match alert.kind {
            UsageAlertKind::Threshold { percent } => Some(percent),
            UsageAlertKind::Reset => None,
        }
    }

    #[test]
    fn default_threshold_is_80_and_sanitize_works() {
        assert_eq!(AlertSettings::default().thresholds, vec![80]);
        assert!(AlertSettings::default().enabled);
        let clean = AlertSettings::sanitize_thresholds(&[95, 80, 80, 5, 100, 10, 20, 30, 40, 50, 60, 70]);
        assert_eq!(clean, vec![10, 20, 30, 40, 50, 60]);
        assert_eq!(clean.len(), MAX_THRESHOLDS);
        assert!(AlertSettings::sanitize_thresholds(&[9, 96, 100, 0]).is_empty());
    }

    #[test]
    fn fires_once_when_crossing_eighty() {
        let mut tracker = UsageTracker::new();
        assert!(tracker.observe(&snap("codex", "a", "5h", 50.0, Some(1000)), 1).is_empty());
        let alerts = tracker.observe(&snap("codex", "a", "5h", 85.0, Some(1000)), 2);
        assert_eq!(alerts.len(), 1);
        assert_eq!(threshold(&alerts[0]), Some(80));
        assert_eq!(alerts[0].provider, "codex");
        assert_eq!(alerts[0].window, "5h");
        assert!(tracker.observe(&snap("codex", "a", "5h", 86.0, Some(1000)), 3).is_empty());
        assert!(tracker.observe(&snap("codex", "a", "5h", 99.0, Some(1000)), 4).is_empty());
        let alerts = tracker.observe(&snap("codex", "a", "5h", 100.0, Some(1000)), 5);
        assert_eq!(alerts.len(), 1);
        assert_eq!(threshold(&alerts[0]), Some(100));
        assert!(tracker.observe(&snap("codex", "a", "5h", 100.0, Some(1000)), 6).is_empty());
    }

    #[test]
    fn jumping_straight_to_100_reports_only_100() {
        let mut tracker = UsageTracker::new();
        let alerts = tracker.observe(&snap("codex", "a", "5h", 100.0, None), 1);
        assert_eq!(alerts.len(), 1);
        assert_eq!(threshold(&alerts[0]), Some(100));
        // Even if the configured tier rises later, nothing replays in this cycle.
        tracker.settings.set_thresholds(&[80, 90]);
        assert!(tracker.observe(&snap("codex", "a", "5h", 100.0, None), 2).is_empty());
    }

    #[test]
    fn multiple_tiers_fire_once_each_and_only_highest_of_a_step() {
        let mut tracker = UsageTracker::new();
        tracker.settings.set_thresholds(&[80, 90, 95]);
        // Jump across 80 and 90: only 90 is surfaced immediately.
        let alerts = tracker.observe(&snap("codex", "a", "7d", 92.0, None), 1);
        assert_eq!(alerts.iter().filter_map(threshold).collect::<Vec<_>>(), vec![90]);
        // Crossing 95 later fires 95.
        let alerts = tracker.observe(&snap("codex", "a", "7d", 96.0, None), 2);
        assert_eq!(alerts.iter().filter_map(threshold).collect::<Vec<_>>(), vec![95]);
        assert!(tracker.observe(&snap("codex", "a", "7d", 97.0, None), 3).is_empty());
    }

    #[test]
    fn windows_and_accounts_are_tracked_independently() {
        let mut tracker = UsageTracker::new();
        assert_eq!(tracker.observe(&snap("codex", "a", "5h", 85.0, None), 1).len(), 1);
        // Different window on same account.
        assert_eq!(tracker.observe(&snap("codex", "a", "7d", 85.0, None), 2).len(), 1);
        // Different account, same window label.
        assert_eq!(tracker.observe(&snap("codex", "b", "5h", 85.0, None), 3).len(), 1);
        // Same account/window again: no repeat.
        assert!(tracker.observe(&snap("codex", "a", "5h", 86.0, None), 4).is_empty());
        // Different provider with the same account/window label is distinct.
        assert_eq!(tracker.observe(&snap("antigravity", "a", "5h", 85.0, None), 5).len(), 1);
    }

    #[test]
    fn reset_by_new_resets_at_reports_reset_and_rearms_thresholds() {
        let mut tracker = UsageTracker::new();
        assert!(tracker.observe(&snap("codex", "a", "5h", 40.0, Some(1000)), 1).is_empty());
        assert_eq!(tracker.observe(&snap("codex", "a", "5h", 85.0, Some(1000)), 2).len(), 1);
        // New reset timestamp = new cycle.
        let alerts = tracker.observe(&snap("codex", "a", "5h", 10.0, Some(2000)), 3);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, UsageAlertKind::Reset);
        // Crossing 80 again in the new cycle alerts again.
        let alerts = tracker.observe(&snap("codex", "a", "5h", 82.0, Some(2000)), 4);
        assert_eq!(alerts.iter().filter_map(threshold).collect::<Vec<_>>(), vec![80]);
    }

    #[test]
    fn reset_detected_by_usage_drop_when_resets_at_is_missing() {
        let mut tracker = UsageTracker::new();
        tracker.observe(&snap("dsh", "a", "credits", 88.0, None), 1);
        let alerts = tracker.observe(&snap("dsh", "a", "credits", 3.0, None), 2);
        assert_eq!(alerts.len(), 1);
        assert_eq!(alerts[0].kind, UsageAlertKind::Reset);
        let alerts = tracker.observe(&snap("dsh", "a", "credits", 85.0, None), 3);
        assert_eq!(alerts.iter().filter_map(threshold).collect::<Vec<_>>(), vec![80]);
    }

    #[test]
    fn restart_does_not_replay_alerts() {
        let mut tracker = UsageTracker::new();
        assert_eq!(tracker.observe(&snap("codex", "a", "5h", 85.0, Some(1000)), 1).len(), 1);
        let json = serde_json::to_string(&tracker).unwrap();
        let mut restored: UsageTracker = serde_json::from_str(&json).unwrap();
        assert!(restored.observe(&snap("codex", "a", "5h", 86.0, Some(1000)), 2).is_empty());
        // 100 is still due exactly once.
        let alerts = restored.observe(&snap("codex", "a", "5h", 100.0, Some(1000)), 3);
        assert_eq!(alerts.iter().filter_map(threshold).collect::<Vec<_>>(), vec![100]);
    }

    #[test]
    fn disabled_alerts_still_track_progress_without_emitting() {
        let mut tracker = UsageTracker::new();
        tracker.settings.enabled = false;
        assert!(tracker.observe(&snap("codex", "a", "5h", 85.0, Some(1000)), 1).is_empty());
        tracker.settings.enabled = true;
        // Already crossed while disabled: no replay.
        assert!(tracker.observe(&snap("codex", "a", "5h", 86.0, Some(1000)), 2).is_empty());
        assert_eq!(tracker.observe(&snap("codex", "a", "5h", 100.0, Some(1000)), 3).len(), 1);
    }

    #[test]
    fn paused_observation_marks_reached_without_alerting() {
        let mut tracker = UsageTracker::new();
        tracker.mark_reached(&snap("codex", "a", "5h", 90.0, Some(1000)));
        assert!(tracker.observe(&snap("codex", "a", "5h", 91.0, Some(1000)), 1).is_empty());
    }

    #[test]
    fn missing_percent_and_non_finite_values_are_ignored() {
        let mut tracker = UsageTracker::new();
        let mut s = snap("codex", "a", "5h", f64::NAN, None);
        assert!(tracker.observe(&s, 1).is_empty());
        s.windows[0].used_percent = None;
        assert!(tracker.observe(&s, 2).is_empty());
        assert!(tracker.states.is_empty());
    }

    #[test]
    fn reset_alert_can_be_disabled() {
        let mut tracker = UsageTracker::new();
        tracker.settings.notify_on_reset = false;
        tracker.observe(&snap("codex", "a", "5h", 10.0, Some(1000)), 1);
        let alerts = tracker.observe(&snap("codex", "a", "5h", 5.0, Some(2000)), 2);
        assert!(alerts.is_empty());
        // Thresholds are re-armed regardless.
        assert_eq!(tracker.observe(&snap("codex", "a", "5h", 85.0, Some(2000)), 3).len(), 1);
    }

    #[test]
    fn stale_detection() {
        let s = UsageSnapshot {
            provider: "codex".into(),
            account: "a".into(),
            plan: None,
            windows: vec![],
            fetched_at: 1_000,
            ttl_ms: 500,
            source: None,
        };
        assert!(!s.is_stale(1_400));
        assert!(!s.is_stale(1_500));
        assert!(s.is_stale(1_501));
    }
}
