//! Read-only Antigravity (Gemini / Claude / GPT quota) usage adapter.
//!
//! ## Where the data comes from
//!
//! The local Antigravity state was inspected read-only on 2026-12-15 with the
//! official CLI `agy.exe` 1.5.30 installed:
//!
//! * `%USERPROFILE%\.gemini\antigravity` — IDE state (`brain`, `conversations`,
//!   `builtin`, `cache`, `daemon`, ...), no quota snapshot;
//! * `%USERPROFILE%\.gemini\antigravity-cli` — CLI state (`brain`,
//!   `conversations`, `cache\marketplaces`, `log`, `settings.json`), no quota
//!   snapshot (`cache` only holds marketplace metadata and onboarding state);
//! * `%USERPROFILE%\.gemini\config` — `config.json`, MCP/skills, no quota;
//! * `%USERPROFILE%\.gemini\cache` — does not exist;
//! * `%LOCALAPPDATA%\agy` — only `bin\agy.exe`.
//!
//! There is therefore no local file to parse. The official CLI itself exposes
//! the signed-in account's quota through a dedicated subcommand (added in
//! 1.5.22; `agy.exe usage --help` on 1.5.30 prints "Show account quota
//! usage"):
//!
//! ```text
//! agy.exe usage --json
//! ```
//!
//! Observed report shape (the captured sanitized sample lives in
//! `crates/core/tests/fixtures/antigravity/usage_v1_5_30.json`):
//!
//! ```json
//! {"conversation_id":"","status":"SUCCESS","response":"...","num_turns":0,
//!  "usage":{"input_tokens":0,"total_tokens":0},
//!  "command":{"name":"usage","data":{"description":"...","groups":[
//!    {"name":"Gemini Models","buckets":[
//!      {"id":"gemini-weekly","name":"Weekly Limit Remaining","window":"weekly",
//!       "remaining_fraction":0.686038076877594,
//!       "reset_time":"2026-12-20T15:16:05Z"},
//!      {"id":"gemini-5h","name":"Five Hour Limit Remaining","window":"5h",
//!       "remaining_fraction":1,"reset_time":"2026-12-15T00:43:59Z"}]},
//!    {"name":"Claude and GPT models","buckets":[
//!      {"id":"3p-weekly","window":"weekly","remaining_fraction":1},
//!      {"id":"3p-5h","window":"5h","remaining_fraction":1}]}]}}}
//! ```
//!
//! Only that envelope and `command.data.groups[].buckets[]` are interpreted.
//! `remaining_fraction` (0..=1) becomes WinIsland's used share
//! (`(1 - remaining) * 100`), `reset_time` (RFC 3339) becomes Unix
//! milliseconds (the unit `UsageWindow::resets_at` uses), and the prose
//! `response` / `description` / `name` fields are never surfaced.
//!
//! ## Safety and behaviour
//!
//! * The only process started here is the official CLI, invoked
//!   non-interactively as `agy.exe usage --json` with stdin closed, no console
//!   (`DETACHED_PROCESS`), automatic update disabled and a hard 10 second
//!   deadline covering spawn, wait and output collection. On timeout the child
//!   is killed and the call returns `None`. A missing CLI, an old CLI that
//!   lacks `usage`, a non-zero exit or an unrecognised report also yield
//!   `None`; no error text (which could mention an account) is logged.
//! * The CLI performs the authenticated request itself. WinIsland adds no
//!   HTTP client, reads no token/cookie/key file, changes no user config and
//!   prints none of the child's output. Like any CLI run, the CLI may append
//!   its own logs under `%USERPROFILE%\.gemini\antigravity-cli\log`.
//! * The report contains no account identifier or plan, so the snapshot uses
//!   account `"default"` and `plan: None`.
//! * One call blocks for roughly 4 seconds while the CLI runs. Call it from a
//!   background/blocking task, not from the UI thread.
//! * The `/usage` slash-command fallback that older CLIs need is deliberately
//!   not implemented: it would start an agent turn and cannot meet the 10 s
//!   budget. Antigravity CLI 1.5.22+ is required.
//!
//! ## Paths
//!
//! * [`default_antigravity_home`] is `%USERPROFILE%\.gemini` (`$HOME/.gemini`
//!   when `USERPROFILE` is absent), overridable with `ANTIGRAVITY_HOME`.
//! * [`latest_antigravity_usage`] first honours `ANTIGRAVITY_CLI_PATH`, then
//!   looks for a CLI installed below `home` (`bin`, `antigravity\bin`,
//!   `antigravity-cli\bin`). Only when `home` is the configured/default home
//!   does it probe the real installation (`%LOCALAPPDATA%\agy\bin\agy.exe`,
//!   `%LOCALAPPDATA%\Microsoft\WinGet\Links\agy.exe`, then `PATH`). A scratch
//!   `home` is therefore hermetic and never launches the user's real CLI.

use crate::usage::{UsageSnapshot, UsageWindow};
use serde_json::Value;
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

/// `provider` value used in every snapshot produced by this module.
pub const PROVIDER: &str = "antigravity";
/// Environment override for the Gemini/Antigravity state root.
pub const HOME_ENV: &str = "ANTIGRAVITY_HOME";
/// Environment override pointing at an explicit `agy.exe`.
pub const CLI_ENV: &str = "ANTIGRAVITY_CLI_PATH";
/// Hard upper bound for one CLI invocation (spawn, run and output read).
pub const CLI_TIMEOUT_MS: u64 = 10_000;
/// Advertised freshness of a snapshot; the app polls less often than this.
pub const SNAPSHOT_TTL_MS: u64 = 60_000;

const CLI_TIMEOUT: Duration = Duration::from_millis(CLI_TIMEOUT_MS);
const MAX_STDOUT_BYTES: u64 = 1024 * 1024;
const MAX_STDERR_BYTES: u64 = 64 * 1024;
/// Mirrors the reference implementation: keep the quota probe from updating
/// the user's CLI in the background.
const UPDATE_ENV: &str = "AGY_CLI_DISABLE_AUTO_UPDATE";

fn non_empty_env(name: &str) -> Option<OsString> {
    std::env::var_os(name).filter(|value| !value.is_empty())
}

/// `ANTIGRAVITY_HOME` when set, else `%USERPROFILE%\.gemini`.
///
/// The returned root is the one that holds `antigravity\`, `antigravity-cli\`
/// and `config\`; it is what [`latest_antigravity_usage`] expects as `home`.
pub fn default_antigravity_home() -> PathBuf {
    if let Some(custom) = non_empty_env(HOME_ENV) {
        return PathBuf::from(custom);
    }
    let profile = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .unwrap_or_default();
    PathBuf::from(profile).join(".gemini")
}

fn cli_file_name() -> &'static str {
    if cfg!(windows) {
        "agy.exe"
    } else {
        "agy"
    }
}

fn home_cli_candidates(home: &Path) -> [PathBuf; 3] {
    let name = cli_file_name();
    [
        home.join("bin").join(name),
        home.join("antigravity").join("bin").join(name),
        home.join("antigravity-cli").join("bin").join(name),
    ]
}

fn system_cli_candidates() -> Vec<PathBuf> {
    let name = cli_file_name();
    let mut candidates = Vec::new();
    if let Some(local) = non_empty_env("LOCALAPPDATA") {
        let root = PathBuf::from(local);
        candidates.push(root.join("agy").join("bin").join(name));
        candidates.push(
            root.join("Microsoft")
                .join("WinGet")
                .join("Links")
                .join(name),
        );
    }
    if let Some(path) = non_empty_env("PATH") {
        for dir in std::env::split_paths(&path) {
            if dir.is_absolute() {
                candidates.push(dir.join(name));
            }
        }
    }
    candidates
}

fn same_path(left: &Path, right: &Path) -> bool {
    if left == right {
        return true;
    }
    let normalize = |path: &Path| -> String {
        let resolved = path.canonicalize().unwrap_or_else(|_| path.to_path_buf());
        let text = resolved.to_string_lossy().replace('/', "\\");
        let text = text.trim_end_matches('\\').to_string();
        if cfg!(windows) {
            text.to_lowercase()
        } else {
            text
        }
    };
    normalize(left) == normalize(right)
}

/// Locate the official Antigravity CLI for `home`.
///
/// Order: `ANTIGRAVITY_CLI_PATH` (when set it is authoritative — a missing
/// file returns `None` instead of silently probing elsewhere), then CLIs
/// installed inside `home`, then the standard per-user installation and
/// `PATH` only when `home` is [`default_antigravity_home`].
pub fn find_antigravity_cli(home: &Path) -> Option<PathBuf> {
    if let Some(custom) = non_empty_env(CLI_ENV) {
        let path = PathBuf::from(custom);
        return path.is_file().then_some(path);
    }
    if let Some(found) = home_cli_candidates(home)
        .into_iter()
        .find(|path| path.is_file())
    {
        return Some(found);
    }
    if !same_path(home, &default_antigravity_home()) {
        return None;
    }
    system_cli_candidates()
        .into_iter()
        .find(|path| path.is_file())
}

fn read_limited<R>(reader: R, limit: u64) -> Option<Receiver<std::io::Result<Vec<u8>>>>
where
    R: Read + Send + 'static,
{
    let (sender, receiver) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .name("winisland-agy-usage".to_string())
        .spawn(move || {
            let mut bytes = Vec::new();
            let mut limited = reader.take(limit.saturating_add(1));
            let result = match limited.read_to_end(&mut bytes) {
                Ok(_) if bytes.len() as u64 > limit => Err(std::io::Error::new(
                    std::io::ErrorKind::InvalidData,
                    "antigravity cli output exceeded limit",
                )),
                Ok(_) => Ok(bytes),
                Err(error) => Err(error),
            };
            let _ = sender.send(result);
        })
        .ok()?;
    Some(receiver)
}

/// Run `exe` with `args`, returning its stdout only when it exits successfully
/// within `timeout`. Stdin is closed, stdout/stderr are captured on helper
/// threads with size caps, and the child is killed when the deadline passes.
fn run_cli(exe: &Path, args: &[&str], timeout: Duration) -> Option<Vec<u8>> {
    let deadline = Instant::now() + timeout;
    let mut command = Command::new(exe);
    command
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env(UPDATE_ENV, "true");
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // DETACHED_PROCESS: no console window flashes for the GUI app and the
        // non-interactive `usage` command cannot grab a console for a prompt.
        const DETACHED_PROCESS: u32 = 0x0000_0008;
        command.creation_flags(DETACHED_PROCESS);
    }
    let mut child = command.spawn().ok()?;
    let (Some(stdout), Some(stderr)) = (child.stdout.take(), child.stderr.take()) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let Some(stdout) = read_limited(stdout, MAX_STDOUT_BYTES) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    let Some(_stderr) = read_limited(stderr, MAX_STDERR_BYTES) else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };

    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => {
                let now = Instant::now();
                if now >= deadline {
                    break None;
                }
                std::thread::sleep((deadline - now).min(Duration::from_millis(10)));
            }
            Err(_) => break None,
        }
    };
    let Some(status) = status else {
        let _ = child.kill();
        let _ = child.wait();
        return None;
    };
    if !status.success() {
        return None;
    }
    let remaining = deadline.saturating_duration_since(Instant::now());
    match stdout.recv_timeout(remaining) {
        Ok(Ok(bytes)) => Some(bytes),
        _ => None,
    }
}

fn run_usage_report(exe: &Path) -> Option<Vec<u8>> {
    run_cli(exe, &["usage", "--json"], CLI_TIMEOUT)
}

/// Query the signed-in account's Antigravity quota. Blocking; up to 10 s.
///
/// Returns `None` when no CLI is found, the CLI fails/times out, the account
/// cannot read quota (API-key / enterprise / workspace modes), the user is not
/// signed in, or the report has no readable percentage windows.
pub fn latest_antigravity_usage(home: &Path, now_ms: u64) -> Option<UsageSnapshot> {
    let exe = find_antigravity_cli(home)?;
    let stdout = run_usage_report(&exe)?;
    let raw = std::str::from_utf8(&stdout).ok()?;
    parse_antigravity_usage(raw, now_ms)
}

fn display_text(value: &Value) -> Option<&str> {
    let text = value.as_str()?.trim();
    (!text.is_empty() && text.chars().count() <= 128 && !text.chars().any(char::is_control))
        .then_some(text)
}

/// Validate the read-only single-turn envelope and return `command.data`.
fn report_data(report: &Value) -> Option<&Value> {
    if report.get("status")?.as_str()? != "SUCCESS" {
        return None;
    }
    if report.get("num_turns")?.as_u64()? != 0 {
        return None;
    }
    if let Some(total) = report.pointer("/usage/total_tokens") {
        if total.as_u64() != Some(0) {
            return None;
        }
    }
    let command = report.get("command")?;
    if command.get("name")?.as_str()? != "usage" {
        return None;
    }
    command.get("data").filter(|data| data.is_object())
}

fn third_party_pool(group_name: Option<&str>) -> &str {
    match group_name {
        Some(name) if name.eq_ignore_ascii_case("Claude models") => "Claude",
        Some(name) if !name.eq_ignore_ascii_case("Claude and GPT models") => name,
        _ => "Claude/GPT",
    }
}

/// `(pool label, cadence)` for bucket ids the reference implementation pins.
fn known_bucket(id: &str, group_name: Option<&str>) -> Option<(String, &'static str)> {
    match id {
        "gemini-5h" => Some(("Gemini".to_string(), "5h")),
        "gemini-weekly" => Some(("Gemini".to_string(), "7d")),
        "3p-5h" => Some((third_party_pool(group_name).to_string(), "5h")),
        "3p-weekly" => Some((third_party_pool(group_name).to_string(), "7d")),
        "gemini-argon-5h" => Some(("Argon".to_string(), "5h")),
        "gemini-argon-wtu-weekly" | "gemini-argon-weekly" => Some(("Argon".to_string(), "7d")),
        _ => None,
    }
}

fn period_label(cadence: Option<&str>) -> Option<&str> {
    match cadence {
        Some("5h") => Some("5h"),
        Some("weekly") => Some("7d"),
        other => other,
    }
}

fn bucket_label(
    id: &str,
    bucket_name: Option<&str>,
    cadence: Option<&str>,
    group_name: Option<&str>,
) -> String {
    if let Some((pool, period)) = known_bucket(id, group_name) {
        return format!("{pool} {period}");
    }
    let detail = bucket_name.or_else(|| period_label(cadence)).unwrap_or(id);
    match group_name {
        Some(group) if group == detail => group.to_string(),
        Some(group) => format!("{group} \u{00b7} {detail}"),
        None => detail.to_string(),
    }
}

/// Keep window labels unique (the web UI keys rows by label) without losing
/// the stable human-readable name.
fn unique_label(label: String, id: &str, seen: &mut BTreeSet<String>) -> String {
    if seen.insert(label.clone()) {
        return label;
    }
    let base = format!("{label} ({id})");
    if seen.insert(base.clone()) {
        return base;
    }
    let mut suffix = 2;
    loop {
        let candidate = format!("{base} #{suffix}");
        if seen.insert(candidate.clone()) {
            return candidate;
        }
        suffix += 1;
    }
}

fn used_percent_from_remaining(bucket: &Value) -> Option<f64> {
    let remaining = bucket.get("remaining_fraction")?.as_f64()?;
    if !remaining.is_finite() || !(0.0..=1.0).contains(&remaining) {
        return None;
    }
    Some(((1.0 - remaining) * 100.0).clamp(0.0, 100.0))
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    // Howard Hinnant's civil-from-days inverse, valid for proleptic Gregorian.
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era = year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

/// Parse the CLI's RFC 3339 `reset_time` into Unix milliseconds.
///
/// Accepts `Z`/`z` or numeric offsets (`+08:00`, `+0800`), optional fractional
/// seconds (millisecond precision, truncated) and a `T`/`t`/space separator.
/// Rejects malformed or impossible dates and non-positive results.
pub fn parse_antigravity_reset_ms(text: &str) -> Option<u64> {
    let text = text.trim();
    if text.len() < 20 || !text.is_ascii() {
        return None;
    }
    let bytes = text.as_bytes();
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !(bytes[10] == b'T' || bytes[10] == b't' || bytes[10] == b' ')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let field = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = &bytes[range];
        if digits.is_empty() || !digits.iter().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        Some(
            digits
                .iter()
                .fold(0i64, |acc, digit| acc * 10 + i64::from(digit - b'0')),
        )
    };
    let year = field(0..4)?;
    let month = field(5..7)?;
    let day = field(8..10)?;
    let hour = field(11..13)?;
    let minute = field(14..16)?;
    let second = field(17..19)?;
    if year < 1 || !(1..=12).contains(&month) || hour > 23 || minute > 59 || second > 59 {
        return None;
    }
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ => {
            if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 {
                29
            } else {
                28
            }
        }
    };
    if day < 1 || day > max_day {
        return None;
    }

    let mut rest = &text[19..];
    let mut millis = 0i64;
    if let Some(after_dot) = rest.strip_prefix('.') {
        let digits = after_dot
            .bytes()
            .take_while(|byte| byte.is_ascii_digit())
            .count();
        if digits == 0 {
            return None;
        }
        let mut value = 0i64;
        let mut scale = 100i64;
        for byte in after_dot.bytes().take(digits).take(3) {
            value += i64::from(byte - b'0') * scale;
            scale /= 10;
        }
        millis = value;
        rest = &after_dot[digits..];
    }
    let offset_seconds = if rest == "Z" || rest == "z" {
        0i64
    } else {
        let sign = match rest.as_bytes().first()? {
            b'+' => 1i64,
            b'-' => -1i64,
            _ => return None,
        };
        let offset = &rest[1..];
        let (hours, minutes) = match offset.len() {
            5 if offset.as_bytes()[2] == b':' => (&offset[0..2], &offset[3..5]),
            4 => (&offset[0..2], &offset[2..4]),
            _ => return None,
        };
        if !hours.bytes().all(|byte| byte.is_ascii_digit())
            || !minutes.bytes().all(|byte| byte.is_ascii_digit())
        {
            return None;
        }
        let hours: i64 = hours.parse().ok()?;
        let minutes: i64 = minutes.parse().ok()?;
        if hours > 23 || minutes > 59 {
            return None;
        }
        sign * (hours * 3600 + minutes * 60)
    };

    let days = days_from_civil(year, month, day);
    let seconds = days
        .checked_mul(86_400)?
        .checked_add(hour * 3600 + minute * 60 + second)?
        .checked_sub(offset_seconds)?;
    let total_ms = seconds.checked_mul(1000)?.checked_add(millis)?;
    u64::try_from(total_ms).ok().filter(|value| *value > 0)
}

/// Parse a raw `agy.exe usage --json` report into a WinIsland snapshot.
///
/// Pure and network-free. Requires a successful single-turn read-only
/// `usage` report (`status == "SUCCESS"`, `num_turns == 0`,
/// `usage.total_tokens == 0` when present, `command.name == "usage"`).
/// Buckets that are disabled, lack a valid `remaining_fraction` or sit in a
/// malformed group are skipped; windows with percentages are sorted most-used
/// first (stable, so report order breaks ties). Returns `None` for malformed
/// reports and for valid reports that expose no percentage windows.
pub fn parse_antigravity_usage(raw: &str, now_ms: u64) -> Option<UsageSnapshot> {
    let raw = raw.strip_prefix('\u{feff}').unwrap_or(raw);
    let report: Value = serde_json::from_str(raw).ok()?;
    let data = report_data(&report)?;
    let groups: &[Value] = match data.get("groups") {
        None | Some(Value::Null) => &[],
        Some(Value::Array(groups)) => groups,
        Some(_) => return None,
    };

    let mut windows = Vec::new();
    let mut seen_labels = BTreeSet::new();
    for group in groups {
        let Some(buckets) = group.get("buckets").and_then(Value::as_array) else {
            continue;
        };
        let group_name = display_text(&group["name"]);
        for bucket in buckets {
            let Some(id) = display_text(&bucket["id"]) else {
                continue;
            };
            if bucket.get("disabled").and_then(Value::as_bool) == Some(true) {
                continue;
            }
            let Some(used_percent) = used_percent_from_remaining(bucket) else {
                continue;
            };
            let bucket_name = display_text(&bucket["name"]);
            let cadence = display_text(&bucket["window"]);
            let label = unique_label(
                bucket_label(id, bucket_name, cadence, group_name),
                id,
                &mut seen_labels,
            );
            let resets_at = bucket
                .get("reset_time")
                .and_then(Value::as_str)
                .and_then(parse_antigravity_reset_ms);
            let detail = bucket
                .get("remaining_amount")
                .and_then(Value::as_f64)
                .filter(|amount| amount.is_finite() && *amount >= 0.0)
                .map(|amount| format!("{amount} remaining"));
            windows.push(UsageWindow {
                label,
                used_percent: Some(used_percent),
                resets_at,
                detail,
            });
        }
    }
    if windows.is_empty() {
        return None;
    }
    windows.sort_by(|left, right| {
        right
            .used_percent
            .unwrap_or(0.0)
            .total_cmp(&left.used_percent.unwrap_or(0.0))
    });
    Some(UsageSnapshot {
        provider: PROVIDER.to_string(),
        account: "default".to_string(),
        plan: None,
        windows,
        fetched_at: now_ms,
        ttl_ms: SNAPSHOT_TTL_MS,
        source: Some("antigravity-cli".to_string()),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const NOW: u64 = 1_797_300_000_000;
    const CAPTURED: &str = include_str!("../../tests/fixtures/antigravity/usage_v1_5_30.json");

    fn report(data: Value) -> String {
        json!({
            "conversation_id": "",
            "status": "SUCCESS",
            "response": "fixture response text",
            "duration_seconds": 0,
            "num_turns": 0,
            "usage": {
                "input_tokens": 0,
                "output_tokens": 0,
                "thinking_tokens": 0,
                "cache_read_tokens": 0,
                "total_tokens": 0
            },
            "command": { "name": "usage", "data": data }
        })
        .to_string()
    }

    fn labels(snapshot: &UsageSnapshot) -> Vec<&str> {
        snapshot
            .windows
            .iter()
            .map(|window| window.label.as_str())
            .collect()
    }

    struct EnvGuard {
        key: &'static str,
        old: Option<OsString>,
    }

    impl EnvGuard {
        fn set(key: &'static str, value: &str) -> Self {
            let old = std::env::var_os(key);
            std::env::set_var(key, value);
            Self { key, old }
        }
    }

    impl Drop for EnvGuard {
        fn drop(&mut self) {
            match &self.old {
                Some(value) => std::env::set_var(self.key, value),
                None => std::env::remove_var(self.key),
            }
        }
    }

    #[test]
    fn parses_captured_cli_report_with_remaining_converted_to_used() {
        let snapshot = parse_antigravity_usage(CAPTURED, NOW).expect("captured report parses");
        assert_eq!(snapshot.provider, "antigravity");
        assert_eq!(snapshot.account, "default");
        assert_eq!(snapshot.plan, None);
        assert_eq!(snapshot.source.as_deref(), Some("antigravity-cli"));
        assert_eq!(snapshot.fetched_at, NOW);
        assert_eq!(snapshot.ttl_ms, SNAPSHOT_TTL_MS);
        assert_eq!(
            labels(&snapshot),
            ["Gemini 7d", "Gemini 5h", "Claude/GPT 7d", "Claude/GPT 5h"]
        );

        let weekly = &snapshot.windows[0];
        let expected_used = (1.0 - 0.686_038_076_877_594) * 100.0;
        assert!((weekly.used_percent.unwrap() - expected_used).abs() < 1e-9);
        assert_eq!(weekly.resets_at, Some(1_797_779_765_000));
        assert_eq!(weekly.detail, None);

        let five_hour = &snapshot.windows[1];
        assert_eq!(five_hour.used_percent, Some(0.0));
        assert_eq!(five_hour.resets_at, Some(1_797_295_439_000));

        // The third-party buckets carried no reset_time in this capture.
        assert_eq!(snapshot.windows[2].used_percent, Some(0.0));
        assert_eq!(snapshot.windows[2].resets_at, None);
        assert_eq!(snapshot.windows[3].used_percent, Some(0.0));
        assert_eq!(snapshot.windows[3].resets_at, None);
        assert!(snapshot
            .windows
            .iter()
            .all(|window| window.detail.is_none()));
    }

    #[test]
    fn keeps_distinct_model_pools_and_sorts_most_used_first() {
        let raw = report(json!({
            "description": "ignored prose",
            "groups": [
                {"name": "Gemini Models", "buckets": [
                    {"id": "gemini-weekly", "window": "weekly", "remaining_fraction": 0.25},
                    {"id": "gemini-5h", "window": "5h", "remaining_fraction": 0.25}
                ]},
                {"name": "Claude and GPT models", "buckets": [
                    {"id": "3p-weekly", "window": "weekly", "remaining_fraction": 0.0},
                    {"id": "3p-5h", "window": "5h", "remaining_fraction": 1.0}
                ]},
                {"name": "Gemini 4 Argon", "buckets": [
                    {"id": "gemini-argon-wtu-weekly", "remaining_fraction": 0.1}
                ]},
                {"name": "Future Pool", "buckets": [
                    {"id": "future-monthly", "name": "Monthly Allowance", "window": "monthly",
                     "remaining_fraction": 0.125}
                ]}
            ]
        }));
        let snapshot = parse_antigravity_usage(&raw, NOW).unwrap();
        assert_eq!(
            labels(&snapshot),
            [
                "Claude/GPT 7d",
                "Argon 7d",
                "Future Pool \u{00b7} Monthly Allowance",
                "Gemini 7d",
                "Gemini 5h",
                "Claude/GPT 5h"
            ]
        );
        let used: Vec<f64> = snapshot
            .windows
            .iter()
            .map(|window| window.used_percent.unwrap())
            .collect();
        assert_eq!(used, [100.0, 90.0, 87.5, 75.0, 75.0, 0.0]);
    }

    #[test]
    fn third_party_windows_follow_the_reported_group_name() {
        for (name, expected) in [
            (Some("Claude models"), "Claude"),
            (Some("Partner pool"), "Partner pool"),
            (None, "Claude/GPT"),
        ] {
            let raw = report(json!({
                "groups": [{"name": name, "buckets": [
                    {"id": "3p-5h", "remaining_fraction": 0.5},
                    {"id": "3p-weekly", "disabled": true}
                ]}]
            }));
            let snapshot = parse_antigravity_usage(&raw, NOW).unwrap();
            assert_eq!(labels(&snapshot), [format!("{expected} 5h")]);
        }
    }

    #[test]
    fn unavailable_buckets_are_skipped_without_fabricating_zero() {
        let raw = report(json!({
            "groups": [{"buckets": [
                {"id": "disabled", "disabled": true, "remaining_fraction": 0,
                 "reset_time": "2026-11-27T06:16:37+08:00"},
                {"id": "missing"},
                {"id": "string-fraction", "remaining_fraction": "0.5"},
                {"id": "too-large", "remaining_fraction": 1.2, "reset_time": "invalid"},
                {"id": "negative", "remaining_fraction": -0.1},
                {"id": "tiny", "remaining_fraction": 1e-100}
            ]}]
        }));
        let snapshot = parse_antigravity_usage(&raw, NOW).unwrap();
        assert_eq!(labels(&snapshot), ["tiny"]);
        let percent = snapshot.windows[0].used_percent.unwrap();
        assert!((99.999..=100.0).contains(&percent));
        assert_eq!(snapshot.windows[0].resets_at, None);
    }

    #[test]
    fn envelope_must_be_a_clean_read_only_usage_report() {
        let valid = json!({"groups": [{"buckets": [
            {"id": "gemini-5h", "remaining_fraction": 0.5}
        ]}]});
        assert!(parse_antigravity_usage(&report(valid.clone()), NOW).is_some());

        for (name, data) in [("credits", valid.clone()), ("usage2", valid.clone())] {
            let raw = json!({
                "status": "SUCCESS", "num_turns": 0,
                "usage": {"total_tokens": 0},
                "command": {"name": name, "data": data}
            })
            .to_string();
            assert!(
                parse_antigravity_usage(&raw, NOW).is_none(),
                "command {name}"
            );
        }

        let mut base: Value = serde_json::from_str(&report(valid.clone())).unwrap();
        base["num_turns"] = json!(1);
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["num_turns"] = json!(0);
        base["usage"]["total_tokens"] = json!(1);
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["usage"]["total_tokens"] = json!(0);
        base["status"] = json!("ERROR");
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["status"] = json!("SUCCESS");
        base["command"]["data"] = json!([valid]);
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["command"]["data"] = json!({"groups": 0});
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["command"]["data"] = json!({"groups": []});
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["command"]["data"] = json!({"description": "No quota details"});
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_none());
        base["command"]["data"] = json!({"groups": [{"buckets": [
            {"id": "gemini-5h", "remaining_fraction": 0.5}
        ]}]});
        base["num_turns"] = json!(0);
        assert!(parse_antigravity_usage(&base.to_string(), NOW).is_some());

        assert!(parse_antigravity_usage("not json", NOW).is_none());
        assert!(parse_antigravity_usage("[]", NOW).is_none());
        assert!(parse_antigravity_usage("null", NOW).is_none());
        assert!(parse_antigravity_usage(&format!("\u{feff}{}", report(valid)), NOW).is_some());
    }

    #[test]
    fn malformed_groups_are_skipped_and_missing_total_tokens_is_tolerated() {
        let raw = json!({
            "status": "SUCCESS", "num_turns": 0,
            "command": {"name": "usage", "data": {"groups": [
                {"name": "No buckets", "buckets": "not an array"},
                "not an object",
                {"buckets": ["not an object", {"remaining_fraction": 0.5},
                    {"id": "ok", "remaining_fraction": 0.75, "reset_time": 123}]}
            ]}}
        })
        .to_string();
        let snapshot = parse_antigravity_usage(&raw, NOW).unwrap();
        assert_eq!(labels(&snapshot), ["ok"]);
        assert_eq!(snapshot.windows[0].used_percent, Some(25.0));
        assert_eq!(snapshot.windows[0].resets_at, None);
    }

    #[test]
    fn labels_stay_unique_when_groups_reuse_bucket_names() {
        let raw = report(json!({
            "groups": [
                {"name": "Pool A", "buckets": [
                    {"id": "x", "name": "Extra", "remaining_fraction": 0.5},
                    {"id": "x", "name": "Extra", "remaining_fraction": 0.4},
                    {"id": "x", "name": "Extra", "remaining_fraction": 0.3}
                ]},
                {"name": "Pool B", "buckets": [
                    {"id": "x", "name": "Extra", "remaining_fraction": 0.2}
                ]}
            ]
        }));
        let snapshot = parse_antigravity_usage(&raw, NOW).unwrap();
        // Used share: Pool B 80 %, Pool A #2 70 %, Pool A (x) 60 %, Pool A 50 %.
        assert_eq!(
            labels(&snapshot),
            [
                "Pool B \u{00b7} Extra",
                "Pool A \u{00b7} Extra (x) #2",
                "Pool A \u{00b7} Extra (x)",
                "Pool A \u{00b7} Extra"
            ]
        );
        let unique: BTreeSet<&str> = labels(&snapshot).into_iter().collect();
        assert_eq!(unique.len(), 4);
    }

    #[test]
    fn remaining_amount_is_exposed_in_detail_only_when_valid() {
        let raw = report(json!({
            "groups": [{"name": "Claude models", "buckets": [
                {"id": "3p-5h", "remaining_fraction": 0.5, "remaining_amount": 12.5},
                {"id": "3p-weekly", "remaining_fraction": 0.25, "remaining_amount": 0},
                {"id": "3p-extra", "window": "weekly", "remaining_fraction": 1,
                 "remaining_amount": -3}
            ]}]
        }));
        let snapshot = parse_antigravity_usage(&raw, NOW).unwrap();
        // Unknown ids fall back to "group · detail" with the group name as
        // reported; the weekly cadence is displayed as 7d. Rows are sorted
        // most-used first: 75 %, 50 %, 0 %.
        assert_eq!(
            labels(&snapshot),
            ["Claude 7d", "Claude 5h", "Claude models · 7d"]
        );
        assert_eq!(snapshot.windows[0].detail.as_deref(), Some("0 remaining"));
        assert_eq!(
            snapshot.windows[1].detail.as_deref(),
            Some("12.5 remaining")
        );
        assert_eq!(snapshot.windows[2].detail, None);

        let raw = report(json!({"groups": [{"buckets": [
            {"id": "raw", "remaining_amount": 5}
        ]}]}));
        assert!(parse_antigravity_usage(&raw, NOW).is_none());
    }

    #[test]
    fn reset_time_parser_handles_rfc3339_offsets_and_fractions() {
        assert_eq!(
            parse_antigravity_reset_ms("2026-11-26T22:16:37Z"),
            Some(1_795_731_397_000)
        );
        assert_eq!(
            parse_antigravity_reset_ms("2026-11-27T06:16:37+08:00"),
            Some(1_795_731_397_000)
        );
        assert_eq!(
            parse_antigravity_reset_ms("2026-11-27T06:16:37+0800"),
            Some(1_795_731_397_000)
        );
        assert_eq!(
            parse_antigravity_reset_ms("2026-11-26T17:16:37.5-05:00"),
            Some(1_795_731_397_500)
        );
        assert_eq!(
            parse_antigravity_reset_ms("2026-11-26t22:16:37.123456z"),
            Some(1_795_731_397_123)
        );
        assert_eq!(
            parse_antigravity_reset_ms("2026-11-26 22:16:37.05Z"),
            Some(1_795_731_397_050)
        );
        assert_eq!(
            parse_antigravity_reset_ms("2024-02-29T00:00:00Z"),
            Some(1_709_164_800_000)
        );

        for invalid in [
            "",
            "not a date",
            "2026-11-26T22:16:37",
            "2026-11-26T22:16:37+08",
            "2026-11-26T22:16:37.Z",
            "2026-11-26T22:16:37.5",
            "2026-11-26T24:00:00Z",
            "2026-11-26T22:60:00Z",
            "2026-11-26T22:16:60Z",
            "2026-13-01T00:00:00Z",
            "2026-02-30T00:00:00Z",
            "2023-02-29T00:00:00Z",
            "2026-11-26T22:16:37+24:00",
            "2026-11-26T22:16:37+08:60",
            "1970-01-01T00:00:00Z",
            "1969-12-31T23:59:59.999Z",
            "\u{00e9}026-11-26T22:16:37Z",
        ] {
            assert_eq!(
                parse_antigravity_reset_ms(invalid),
                None,
                "should reject {invalid:?}"
            );
        }
    }

    #[test]
    fn home_defaults_to_gemini_under_userprofile_and_honours_env() {
        let guard = EnvGuard::set(HOME_ENV, r"C:\custom\gemini-home");
        assert_eq!(
            default_antigravity_home(),
            PathBuf::from(r"C:\custom\gemini-home")
        );
        drop(guard);

        let profile = std::env::var_os("USERPROFILE")
            .or_else(|| std::env::var_os("HOME"))
            .unwrap_or_default();
        assert_eq!(
            default_antigravity_home(),
            PathBuf::from(profile).join(".gemini")
        );
    }

    #[test]
    fn home_local_cli_is_discovered_and_scratch_home_never_uses_real_cli() {
        let home = crate::test_support::temp_dir("antigravity-usage-home");
        let empty = crate::test_support::temp_dir("antigravity-usage-empty");
        let cli = home
            .join("antigravity-cli")
            .join("bin")
            .join(cli_file_name());
        std::fs::create_dir_all(cli.parent().unwrap()).unwrap();
        std::fs::write(&cli, b"not a real executable").unwrap();
        assert_eq!(find_antigravity_cli(&home), Some(cli));

        // No CLI inside this scratch root: discovery must stay hermetic even
        // when the user's real CLI is installed.
        assert_eq!(find_antigravity_cli(&empty), None);
        let started = Instant::now();
        assert!(latest_antigravity_usage(&empty, NOW).is_none());
        assert!(started.elapsed() < Duration::from_secs(2));

        // A "CLI" that is not executable fails cleanly instead of panicking.
        assert!(latest_antigravity_usage(&home, NOW).is_none());
    }

    #[test]
    fn bounded_readers_enforce_the_output_limit() {
        let receiver = read_limited(std::io::Cursor::new(vec![b'x'; 10]), 4).unwrap();
        assert!(receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap()
            .is_err());
        let receiver = read_limited(std::io::Cursor::new(b"abcd".to_vec()), 4).unwrap();
        assert_eq!(
            receiver
                .recv_timeout(Duration::from_secs(2))
                .unwrap()
                .unwrap(),
            b"abcd"
        );
    }

    fn test_binary() -> PathBuf {
        std::env::current_exe().expect("current test executable")
    }

    fn test_name(fixture: &str) -> String {
        let module = module_path!();
        let module = module
            .split_once("::")
            .map(|(_, rest)| rest)
            .unwrap_or(module);
        format!("{module}::{fixture}")
    }

    #[test]
    fn process_runner_collects_output_and_rejects_failed_exits() {
        let exe = test_binary();
        let ok_name = test_name("cli_stdout_fixture");
        let output = run_cli(
            &exe,
            &["--exact", &ok_name, "--ignored", "--nocapture"],
            Duration::from_secs(10),
        )
        .expect("fixture output");
        assert!(String::from_utf8_lossy(&output).contains("WINISLAND_AGY_STDOUT_FIXTURE"));

        let fail_name = test_name("cli_failure_fixture");
        assert!(run_cli(
            &exe,
            &["--exact", &fail_name, "--ignored", "--nocapture"],
            Duration::from_secs(10),
        )
        .is_none());
    }

    #[test]
    fn process_runner_enforces_the_hard_timeout() {
        let exe = test_binary();
        let name = test_name("cli_sleep_fixture");
        let started = Instant::now();
        let output = run_cli(
            &exe,
            &["--exact", &name, "--ignored", "--nocapture"],
            Duration::from_millis(250),
        );
        let elapsed = started.elapsed();
        assert!(output.is_none());
        assert!(
            elapsed < Duration::from_secs(3),
            "timed-out child was not killed promptly: {elapsed:?}"
        );
    }

    /// Live read-only probe. Not run by default because it starts the official
    /// CLI and reads the real account's quota:
    ///
    /// `cargo test -p winisland-core antigravity_usage -- --ignored --nocapture`
    #[test]
    #[ignore = "starts the installed Antigravity CLI and reads the real account quota"]
    fn live_reads_real_antigravity_home() {
        let home = default_antigravity_home();
        // The official CLI's own network round trips vary from ~4 s to >6 s,
        // so this manual probe tries a few times; every attempt still uses the
        // production 10 s bound and returns `None` when it expires.
        let mut snapshot = None;
        let mut elapsed = Duration::ZERO;
        for attempt in 1..=4 {
            let started = Instant::now();
            snapshot = latest_antigravity_usage(&home, crate::protocol::now_ms());
            elapsed = started.elapsed();
            println!(
                "LIVE antigravity attempt {attempt}: {} ms -> {}",
                elapsed.as_millis(),
                if snapshot.is_some() {
                    "snapshot"
                } else {
                    "unavailable"
                }
            );
            if snapshot.is_some() {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
        match snapshot {
            Some(snapshot) => {
                println!(
                    "LIVE antigravity snapshot in {} ms: provider={} account={} source={:?} ttl_ms={} windows={}",
                    elapsed.as_millis(),
                    snapshot.provider,
                    snapshot.account,
                    snapshot.source,
                    snapshot.ttl_ms,
                    snapshot.windows.len()
                );
                for window in &snapshot.windows {
                    println!(
                        "  label={:?} used_percent={:?} resets_at={:?} detail={:?}",
                        window.label, window.used_percent, window.resets_at, window.detail
                    );
                }
            }
            None => println!(
                "LIVE antigravity snapshot unavailable after {} ms (CLI missing, timed out, not signed in, or no readable quota)",
                elapsed.as_millis()
            ),
        }
    }

    #[test]
    #[ignore = "subprocess fixture for process_runner_collects_output_and_rejects_failed_exits"]
    fn cli_stdout_fixture() {
        println!("WINISLAND_AGY_STDOUT_FIXTURE");
    }

    #[test]
    #[ignore = "subprocess fixture for process_runner_collects_output_and_rejects_failed_exits"]
    fn cli_failure_fixture() {
        panic!("deliberate fixture failure");
    }

    #[test]
    #[ignore = "subprocess fixture for process_runner_enforces_the_hard_timeout"]
    fn cli_sleep_fixture() {
        std::thread::sleep(Duration::from_secs(5));
    }
}
