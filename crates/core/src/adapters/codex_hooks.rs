//! Codex hooks integration (`$CODEX_HOME/hooks.json`, usually
//! `%USERPROFILE%\.codex\hooks.json`).
//!
//! Codex hooks are configured as `hooks.<Event>` → matcher groups →
//! `{ "type": "command", "command": ..., "commandWindows": ..., "timeout": s }`.
//! WinIsland adds one managed handler per event and never touches any other
//! handler, group, matcher or top-level metadata.

use super::{normalize_helper_path, quote_exe, read_optional, write_with_backup, AdapterError, HookInspection, HookMutation};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Events registered by WinIsland and their hook timeout in seconds.
pub const MANAGED_EVENTS: &[(&str, u32)] = &[
    ("SessionStart", 5),
    ("UserPromptSubmit", 5),
    ("PreToolUse", 5),
    ("PostToolUse", 5),
    ("PermissionRequest", 3600),
    ("Stop", 5),
    ("Interrupt", 3),
    ("SessionEnd", 3),
];

/// `$CODEX_HOME` when set, otherwise `%USERPROFILE%\.codex` (or `$HOME/.codex`).
pub fn default_codex_home() -> PathBuf {
    if let Ok(custom) = std::env::var("CODEX_HOME") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    let profile = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    PathBuf::from(profile).join(".codex")
}

pub fn codex_hooks_path(codex_home: &Path) -> PathBuf {
    codex_home.join("hooks.json")
}

fn handler_for(helper_path: &str, timeout: u32) -> Value {
    let command = format!("{} --source codex", quote_exe(helper_path));
    json!({
        "type": "command",
        "command": command,
        "commandWindows": command,
        "timeout": timeout
    })
}

/// True when this handler object is one WinIsland installed.
pub fn is_ours_handler(handler: &Value) -> bool {
    for key in ["command", "commandWindows"] {
        if let Some(command) = handler.get(key).and_then(Value::as_str) {
            let lower = command.to_lowercase();
            if lower.contains("winisland-hook") || (lower.contains("winisland") && lower.contains("--source codex")) {
                return true;
            }
        }
    }
    false
}

/// Remove every WinIsland handler from `root["hooks"]`, dropping groups and
/// events that become empty. Returns the number of removed handlers.
fn strip_ours(root: &mut Map<String, Value>) -> usize {
    let mut removed = 0usize;
    let Some(hooks) = root.get_mut("hooks").and_then(Value::as_object_mut) else { return 0 };
    let names: Vec<String> = hooks.keys().cloned().collect();
    for name in names {
        let keep_event = match hooks.get_mut(&name) {
            Some(Value::Array(groups)) => {
                let mut kept_groups: Vec<Value> = Vec::new();
                for mut group in groups.drain(..) {
                    let mut changed = false;
                    let mut empty = false;
                    if let Some(group_obj) = group.as_object_mut() {
                        if let Some(handlers) = group_obj.get_mut("hooks").and_then(Value::as_array_mut) {
                            let before = handlers.len();
                            handlers.retain(|handler| !is_ours_handler(handler));
                            if handlers.len() != before {
                                changed = true;
                                removed += before - handlers.len();
                                empty = handlers.is_empty();
                            }
                        }
                    }
                    if changed && empty {
                        continue;
                    }
                    kept_groups.push(group);
                }
                *groups = kept_groups;
                !groups.is_empty()
            }
            _ => true,
        };
        if !keep_event {
            hooks.remove(&name);
        }
    }
    removed
}

fn parse_root(existing: Option<&str>) -> Result<Map<String, Value>, AdapterError> {
    let Some(text) = existing else { return Ok(Map::new()) };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(text)
        .map_err(|err| AdapterError::InvalidConfig(format!("hooks.json is not plain JSON (comments/trailing commas are left untouched): {err}")))?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(AdapterError::InvalidConfig("hooks.json root must be a JSON object".into())),
    }
}

fn serialize_root(root: &Map<String, Value>) -> Result<String, AdapterError> {
    let mut text = serde_json::to_string_pretty(&Value::Object(root.clone()))
        .map_err(|err| AdapterError::InvalidConfig(err.to_string()))?;
    text.push('\n');
    Ok(text)
}

fn managed_event_names() -> Vec<String> {
    MANAGED_EVENTS.iter().map(|(name, _)| (*name).to_string()).collect()
}

/// Pure transformation: return the hooks.json contents with WinIsland's
/// handlers installed/updated while preserving everything else.
pub fn install_codex_hooks(existing: Option<&str>, helper_path: &str) -> Result<HookMutation, AdapterError> {
    let helper = normalize_helper_path(helper_path);
    if helper.is_empty() {
        return Err(AdapterError::MissingHelper);
    }
    let previous_value: Option<Value> = existing.and_then(|text| serde_json::from_str(text).ok());
    let mut root = parse_root(existing)?;
    if let Some(hooks) = root.get("hooks") {
        if !hooks.is_object() {
            return Err(AdapterError::InvalidConfig("`hooks` must be a JSON object".into()));
        }
    }
    strip_ours(&mut root);
    let hooks = root.entry("hooks".to_string()).or_insert_with(|| Value::Object(Map::new()));
    let hooks_map = hooks.as_object_mut().expect("validated above");
    for (event, timeout) in MANAGED_EVENTS {
        let entry = hooks_map.entry((*event).to_string()).or_insert_with(|| Value::Array(Vec::new()));
        let Some(groups) = entry.as_array_mut() else {
            return Err(AdapterError::InvalidConfig(format!("`hooks.{event}` must be an array")));
        };
        groups.push(json!({ "hooks": [handler_for(&helper, *timeout)] }));
    }
    let new_value = Value::Object(root.clone());
    if previous_value.as_ref() == Some(&new_value) {
        return Ok(HookMutation { contents: existing.map(str::to_string), changed: false, installed: true, events: managed_event_names() });
    }
    let text = serialize_root(&root)?;
    Ok(HookMutation { contents: Some(text), changed: true, installed: true, events: managed_event_names() })
}

/// Pure transformation: remove WinIsland handlers. Returns `contents: None`
/// when nothing meaningful is left (the file should be deleted).
pub fn uninstall_codex_hooks(existing: Option<&str>) -> Result<HookMutation, AdapterError> {
    let Some(text) = existing else {
        return Ok(HookMutation { contents: None, changed: false, installed: false, events: Vec::new() });
    };
    if text.trim().is_empty() {
        return Ok(HookMutation { contents: None, changed: false, installed: false, events: Vec::new() });
    }
    let mut root = parse_root(Some(text))?;
    let removed = strip_ours(&mut root);
    if removed == 0 {
        return Ok(HookMutation { contents: Some(text.to_string()), changed: false, installed: false, events: Vec::new() });
    }
    let hooks_empty = root.get("hooks").and_then(Value::as_object).map(|m| m.is_empty()).unwrap_or(false);
    if hooks_empty {
        root.remove("hooks");
    }
    let only_metadata = root.keys().all(|key| key == "description" || key == "$schema");
    if root.is_empty() || only_metadata {
        return Ok(HookMutation { contents: None, changed: true, installed: false, events: Vec::new() });
    }
    let text = serialize_root(&root)?;
    Ok(HookMutation { contents: Some(text), changed: true, installed: false, events: Vec::new() })
}

fn handler_matches(handler: &Value, expected: &Value) -> bool {
    ["type", "command", "commandWindows", "timeout"].iter().all(|key| handler.get(*key) == expected.get(*key))
}

/// Inspect hooks.json without modifying it.
pub fn inspect_codex_hooks(existing: Option<&str>, helper_path: &str) -> HookInspection {
    let mut result = HookInspection::default();
    let helper = normalize_helper_path(helper_path);
    let mut ours_by_event: std::collections::BTreeMap<String, Vec<Value>> = Default::default();
    if let Some(text) = existing {
        if let Ok(Value::Object(root)) = serde_json::from_str::<Value>(text) {
            if let Some(hooks) = root.get("hooks").and_then(Value::as_object) {
                for (event, groups) in hooks {
                    let Some(groups) = groups.as_array() else { continue };
                    for group in groups {
                        let Some(handlers) = group.get("hooks").and_then(Value::as_array) else { continue };
                        for handler in handlers {
                            if is_ours_handler(handler) {
                                ours_by_event.entry(event.clone()).or_default().push(handler.clone());
                            } else {
                                result.other_handlers += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    result.events = ours_by_event.keys().cloned().collect();
    result.installed = !result.events.is_empty();
    if !helper.is_empty() {
        for (event, timeout) in MANAGED_EVENTS {
            let expected = handler_for(&helper, *timeout);
            match ours_by_event.get(*event) {
                None => result.missing_events.push((*event).to_string()),
                Some(handlers) => {
                    if !handlers.iter().any(|handler| handler_matches(handler, &expected)) {
                        result.outdated_events.push((*event).to_string());
                    }
                }
            }
        }
    }
    result.up_to_date = result.installed && !helper.is_empty() && result.missing_events.is_empty() && result.outdated_events.is_empty() && result.outdated_events.is_empty();
    result
}

/// Install/update Codex hooks on disk with backup + atomic replace.
pub fn install_codex_hooks_file(path: &Path, helper_path: &str) -> Result<HookMutation, AdapterError> {
    let existing = read_optional(path)?;
    let mutation = install_codex_hooks(existing.as_deref(), helper_path)?;
    if mutation.changed {
        write_with_backup(path, mutation.contents.as_deref())?;
    }
    Ok(mutation)
}

/// Remove WinIsland's Codex hooks from disk (backup kept). Never touches other hooks.
pub fn uninstall_codex_hooks_file(path: &Path) -> Result<HookMutation, AdapterError> {
    let existing = read_optional(path)?;
    let mutation = uninstall_codex_hooks(existing.as_deref())?;
    if mutation.changed {
        write_with_backup(path, mutation.contents.as_deref())?;
    }
    Ok(mutation)
}

pub fn backup_path(path: &Path) -> PathBuf {
    path.with_extension(format!(
        "{}.winisland.bak",
        path.extension().and_then(|e| e.to_str()).unwrap_or("json")
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELPER: &str = r"C:\Program Files\WinIsland\winisland-hook.exe";

    fn existing_with_other_hooks() -> String {
        serde_json::to_string_pretty(&json!({
            "description": "User hooks",
            "hooks": {
                "PermissionRequest": [
                    { "matcher": "Bash", "hooks": [
                        { "type": "command", "command": "agent-hud --permission-hook codex", "timeout": 86400 }
                    ]}
                ],
                "UserPromptSubmit": [
                    { "hooks": [{ "type": "command", "command": "agent-hud --prompt" }] },
                    { "hooks": [{ "type": "command", "command": "logger --all" }] }
                ],
                "UnknownUserEvent": [ { "hooks": [{ "type": "command", "command": "custom.exe" }] } ]
            }
        }))
        .unwrap()
    }

    #[test]
    fn install_into_missing_config_creates_all_events() {
        let mutation = install_codex_hooks(None, HELPER).unwrap();
        assert!(mutation.changed && mutation.installed);
        let root: Value = serde_json::from_str(mutation.contents.as_ref().unwrap()).unwrap();
        let hooks = root["hooks"].as_object().unwrap();
        for (event, timeout) in MANAGED_EVENTS {
            let groups = hooks[*event].as_array().unwrap();
            assert_eq!(groups.len(), 1);
            let handler = &groups[0]["hooks"][0];
            assert_eq!(handler["type"], "command");
            assert_eq!(handler["command"], format!("\"{HELPER}\" --source codex"));
            assert_eq!(handler["commandWindows"], handler["command"]);
            assert_eq!(handler["timeout"], *timeout);
        }
        assert_eq!(mutation.events.len(), MANAGED_EVENTS.len());
    }

    #[test]
    fn install_preserves_other_hooks_and_groups() {
        let existing = existing_with_other_hooks();
        let mutation = install_codex_hooks(Some(&existing), HELPER).unwrap();
        assert!(mutation.changed);
        let root: Value = serde_json::from_str(mutation.contents.as_ref().unwrap()).unwrap();
        assert_eq!(root["description"], "User hooks");
        let hooks = root["hooks"].as_object().unwrap();
        // Other PermissionRequest handler preserved in its matcher group.
        let groups = hooks["PermissionRequest"].as_array().unwrap();
        let other: Vec<&str> = groups
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap())
            .filter(|h| !is_ours_handler(h))
            .filter_map(|h| h["command"].as_str())
            .collect();
        assert_eq!(other, vec!["agent-hud --permission-hook codex"]);
        // Both pre-existing UserPromptSubmit groups preserved + one managed group appended.
        let prompt_groups = hooks["UserPromptSubmit"].as_array().unwrap();
        let commands: Vec<String> = prompt_groups
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap())
            .filter_map(|h| h["command"].as_str().map(str::to_string))
            .collect();
        assert!(commands.contains(&"agent-hud --prompt".to_string()));
        assert!(commands.contains(&"logger --all".to_string()));
        assert_eq!(commands.iter().filter(|c| c.contains("winisland-hook")).count(), 1);
        // Unknown user event untouched.
        assert_eq!(hooks["UnknownUserEvent"][0]["hooks"][0]["command"], "custom.exe");
    }

    #[test]
    fn install_is_idempotent_and_moves_managed_entries_when_helper_path_changes() {
        let existing = existing_with_other_hooks();
        let first = install_codex_hooks(Some(&existing), HELPER).unwrap();
        let again = install_codex_hooks(first.contents.as_deref(), HELPER).unwrap();
        assert!(!again.changed);
        assert_eq!(again.contents, first.contents);

        let moved = install_codex_hooks(first.contents.as_deref(), r"D:\Tools\WI\winisland-hook.exe").unwrap();
        assert!(moved.changed);
        let root: Value = serde_json::from_str(moved.contents.as_ref().unwrap()).unwrap();
        let ours: Vec<String> = root["hooks"]
            .as_object()
            .unwrap()
            .iter()
            .flat_map(|(_, groups)| groups.as_array().unwrap().clone())
            .flat_map(|g| g["hooks"].as_array().unwrap().clone())
            .filter(|h| is_ours_handler(h))
            .map(|h| h["command"].as_str().unwrap().to_string())
            .collect();
        assert!(!ours.is_empty());
        assert!(ours.iter().all(|c| c.contains(r"D:\Tools\WI\winisland-hook.exe")));
        assert!(ours.iter().all(|c| !c.contains("Program Files")));
        // Each managed event still has exactly one WinIsland handler.
        for (event, _) in MANAGED_EVENTS {
            let count: usize = root["hooks"][*event]
                .as_array()
                .unwrap()
                .iter()
                .flat_map(|g| g["hooks"].as_array().unwrap())
                .filter(|h| is_ours_handler(h))
                .count();
            assert_eq!(count, 1, "{event}");
        }
    }

    #[test]
    fn uninstall_restores_other_hooks_and_reports_semantic_noop() {
        let existing = existing_with_other_hooks();
        let installed = install_codex_hooks(Some(&existing), HELPER).unwrap();
        let removed = uninstall_codex_hooks(installed.contents.as_deref()).unwrap();
        assert!(removed.changed && !removed.installed);
        let root: Value = serde_json::from_str(removed.contents.as_ref().unwrap()).unwrap();
        let before: Value = serde_json::from_str(&existing).unwrap();
        assert_eq!(root, before, "uninstall should restore the user's hooks exactly");
        // Nothing left from WinIsland.
        assert!(inspect_codex_hooks(removed.contents.as_deref(), HELPER).other_handlers > 0);
        assert!(!inspect_codex_hooks(removed.contents.as_deref(), HELPER).installed);
        // Second uninstall is a no-op that leaves the file alone.
        let again = uninstall_codex_hooks(removed.contents.as_deref()).unwrap();
        assert!(!again.changed);
        assert_eq!(again.contents, removed.contents);
    }

    #[test]
    fn uninstall_deletes_file_when_only_winisland_entries_existed() {
        let installed = install_codex_hooks(None, HELPER).unwrap();
        let removed = uninstall_codex_hooks(installed.contents.as_deref()).unwrap();
        assert!(removed.changed);
        assert_eq!(removed.contents, None);
        // Missing file → no-op, no delete intent.
        let missing = uninstall_codex_hooks(None).unwrap();
        assert!(!missing.changed);
        assert_eq!(missing.contents, None);
    }

    #[test]
    fn install_keeps_group_with_mixed_handlers() {
        let existing = json!({
            "hooks": { "Stop": [ { "hooks": [
                { "type": "command", "command": "other-stop.exe" },
                { "type": "command", "command": "\"C:\\old\\winisland-hook.exe\" --source codex", "timeout": 5 }
            ]}]}
        })
        .to_string();
        let installed = install_codex_hooks(Some(&existing), HELPER).unwrap();
        let root: Value = serde_json::from_str(installed.contents.as_ref().unwrap()).unwrap();
        let groups = root["hooks"]["Stop"].as_array().unwrap();
        // The mixed group keeps the other handler; our handler is replaced in a fresh group.
        let unrelated: usize = groups
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap())
            .filter(|h| h["command"] == "other-stop.exe")
            .count();
        assert_eq!(unrelated, 1);
        let ours: usize = groups
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap())
            .filter(|h| is_ours_handler(h))
            .count();
        assert_eq!(ours, 1);
    }

    #[test]
    fn invalid_config_is_rejected_and_left_untouched() {
        // HuJSON style comment is not plain JSON.
        let commented = "{\n  // user comment\n  \"hooks\": {}\n}";
        let err = install_codex_hooks(Some(commented), HELPER).unwrap_err();
        assert!(matches!(err, AdapterError::InvalidConfig(_)));
        // Trailing comma.
        let trailing = "{\"hooks\": {}},";
        assert!(install_codex_hooks(Some(trailing), HELPER).is_err());
        assert!(uninstall_codex_hooks(Some("not json")).is_err());
        // Wrong shapes.
        let arr = "[]";
        assert!(install_codex_hooks(Some(arr), HELPER).is_err());
        let bad_hooks = "{\"hooks\": []}";
        assert!(install_codex_hooks(Some(bad_hooks), HELPER).is_err());
        let bad_event = "{\"hooks\": {\"Stop\": {}}}";
        assert!(install_codex_hooks(Some(bad_event), HELPER).is_err());
        assert!(install_codex_hooks(None, "   ").is_err());
    }

    #[test]
    fn inspection_reports_installed_uptodate_missing_and_outdated() {
        // Nothing installed.
        let empty = inspect_codex_hooks(None, HELPER);
        assert!(!empty.installed && !empty.up_to_date);
        assert_eq!(empty.missing_events.len(), MANAGED_EVENTS.len());

        // Fresh install is up to date.
        let installed = install_codex_hooks(Some(&existing_with_other_hooks()), HELPER).unwrap();
        let info = inspect_codex_hooks(installed.contents.as_deref(), HELPER);
        assert!(info.installed && info.up_to_date);
        assert!(info.missing_events.is_empty() && info.outdated_events.is_empty());
        assert_eq!(info.other_handlers, 4);
        assert_eq!(info.events.len(), MANAGED_EVENTS.len());

        // Different helper path → outdated.
        let moved = inspect_codex_hooks(installed.contents.as_deref(), r"D:\Elsewhere\winisland-hook.exe");
        assert!(moved.installed && !moved.up_to_date);
        assert!(moved.missing_events.is_empty());
        assert_eq!(moved.outdated_events.len(), MANAGED_EVENTS.len());

        // Remove one event from the file → missing that event.
        let mut root: Value = serde_json::from_str(installed.contents.as_ref().unwrap()).unwrap();
        let groups = root["hooks"]["Stop"].as_array_mut().unwrap();
        groups.retain(|g| !g["hooks"].as_array().unwrap().iter().any(is_ours_handler));
        let partial = inspect_codex_hooks(Some(&root.to_string()), HELPER);
        assert!(partial.installed && !partial.up_to_date);
        assert_eq!(partial.missing_events, vec!["Stop".to_string()]);
        // Installing again fills the gap.
        let repaired = install_codex_hooks(Some(&root.to_string()), HELPER).unwrap();
        assert!(inspect_codex_hooks(repaired.contents.as_deref(), HELPER).up_to_date);
    }

    #[test]
    fn file_install_backup_replace_and_uninstall() {
        let dir = crate::test_support::temp_dir("codex-hooks");
        let path = dir.join("hooks.json");
        // Fresh file.
        let first = install_codex_hooks_file(&path, HELPER).unwrap();
        assert!(first.changed);
        assert!(path.exists());
        assert!(!backup_path(&path).exists());
        // Write user hooks over the file, then install should back up and preserve.
        let existing = existing_with_other_hooks();
        std::fs::write(&path, &existing).unwrap();
        let second = install_codex_hooks_file(&path, HELPER).unwrap();
        assert!(second.changed);
        assert_eq!(std::fs::read_to_string(backup_path(&path)).unwrap(), existing);
        let on_disk: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(on_disk["description"], "User hooks");
        // Install again → file unchanged.
        let before = std::fs::read_to_string(&path).unwrap();
        let third = install_codex_hooks_file(&path, HELPER).unwrap();
        assert!(!third.changed);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), before);
        // Uninstall restores user config semantics on disk.
        uninstall_codex_hooks_file(&path).unwrap();
        let restored: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let expected: Value = serde_json::from_str(&existing).unwrap();
        assert_eq!(restored, expected);
    }

    #[test]
    fn file_uninstall_removes_winisland_only_file() {
        let dir = crate::test_support::temp_dir("codex-hooks-only");
        let path = dir.join("hooks.json");
        install_codex_hooks_file(&path, HELPER).unwrap();
        let result = uninstall_codex_hooks_file(&path).unwrap();
        assert!(result.changed);
        assert!(!path.exists());
        // Backs up before deleting.
        assert!(backup_path(&path).exists());
        // Uninstalling again is harmless.
        let again = uninstall_codex_hooks_file(&path).unwrap();
        assert!(!again.changed);
    }

    #[test]
    fn invalid_file_is_not_overwritten() {
        let dir = crate::test_support::temp_dir("codex-hooks-bad");
        let path = dir.join("hooks.json");
        let original = "{ // comment\n }";
        std::fs::write(&path, original).unwrap();
        let err = install_codex_hooks_file(&path, HELPER).unwrap_err();
        assert!(matches!(err, AdapterError::InvalidConfig(_)));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), original);
        assert!(!backup_path(&path).exists());
    }
}
