//! Antigravity hooks integration (`~/.gemini/config/hooks.json` on Windows:
//! `%USERPROFILE%\.gemini\config\hooks.json`).
//!
//! Antigravity's global config is a top-level object of *named definitions*.
//! WinIsland owns exactly one definition (`winisland-antigravity`) and leaves
//! every other definition untouched. The file dialect accepts comments and
//! trailing commas (HuJSON); we refuse to rewrite such files rather than
//! silently dropping the user's comments.
//!
//! Antigravity hooks cannot return approval/answer decisions. WinIsland only
//! observes status, and always emits the documented pass-through output.

use super::{normalize_helper_path, quote_exe, read_optional, write_with_backup, AdapterError, HookInspection, HookMutation};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

pub const MANAGED_NAME: &str = "winisland-antigravity";

/// `(event, uses matcher group)` in the order Antigravity expects.
pub const MANAGED_EVENTS: &[(&str, bool)] = &[
    ("SessionStart", false),
    ("PreInvocation", false),
    ("PreToolUse", true),
    ("PostToolUse", true),
    ("Stop", false),
];
const HANDLER_TIMEOUT_SECONDS: u32 = 5;

pub fn default_antigravity_hooks_path() -> PathBuf {
    let profile = std::env::var("USERPROFILE").or_else(|_| std::env::var("HOME")).unwrap_or_default();
    PathBuf::from(profile).join(".gemini").join("config").join("hooks.json")
}

fn handler_for(helper_path: &str, event: &str) -> Value {
    json!({
        "type": "command",
        "command": format!("{} --source antigravity --event {event}", quote_exe(helper_path)),
        "timeout": HANDLER_TIMEOUT_SECONDS
    })
}

/// The full managed definition for this helper path.
pub fn managed_definition(helper_path: &str) -> Value {
    let mut def = Map::new();
    def.insert("enabled".to_string(), Value::Bool(true));
    for (event, uses_group) in MANAGED_EVENTS {
        let handler = handler_for(helper_path, event);
        let value = if *uses_group {
            json!([{ "matcher": "*", "hooks": [handler] }])
        } else {
            json!([handler])
        };
        def.insert((*event).to_string(), value);
    }
    Value::Object(def)
}

fn handler_is_ours(handler: &Value) -> bool {
    let Some(command) = handler.get("command").and_then(Value::as_str) else { return false };
    let lower = command.to_lowercase();
    lower.contains("winisland-hook") && lower.contains("--source antigravity")
}

/// True only when every handler in `definition` is WinIsland's own, the
/// definition has no unknown keys, and it contains at least one handler.
pub fn definition_is_ours(definition: &Value) -> bool {
    let Some(obj) = definition.as_object() else { return false };
    if obj.is_empty() {
        return false;
    }
    let mut found = false;
    for (key, value) in obj {
        if key == "enabled" {
            if !value.is_boolean() {
                return false;
            }
            continue;
        }
        let Some((_, uses_group)) = MANAGED_EVENTS.iter().find(|(event, _)| event == key) else {
            return false;
        };
        let Some(items) = value.as_array() else { return false };
        if items.is_empty() {
            return false;
        }
        for item in items {
            if *uses_group {
                let Some(hooks) = item.get("hooks").and_then(Value::as_array) else { return false };
                if hooks.is_empty() {
                    return false;
                }
                for handler in hooks {
                    if !handler_is_ours(handler) {
                        return false;
                    }
                    found = true;
                }
            } else if handler_is_ours(item) {
                found = true;
            } else {
                return false;
            }
        }
    }
    found
}

fn parse_root(existing: Option<&str>) -> Result<Map<String, Value>, AdapterError> {
    let Some(text) = existing else { return Ok(Map::new()) };
    if text.trim().is_empty() {
        return Ok(Map::new());
    }
    let value: Value = serde_json::from_str(text).map_err(|err| {
        AdapterError::InvalidConfig(format!(
            "Antigravity hooks.json is not plain JSON (comments or trailing commas are left untouched): {err}"
        ))
    })?;
    match value {
        Value::Object(map) => Ok(map),
        _ => Err(AdapterError::InvalidConfig("Antigravity hooks.json root must be a JSON object".into())),
    }
}

fn serialize_root(root: &Map<String, Value>) -> Result<String, AdapterError> {
    let mut text =
        serde_json::to_string_pretty(&Value::Object(root.clone())).map_err(|err| AdapterError::InvalidConfig(err.to_string()))?;
    text.push('\n');
    Ok(text)
}

/// Pure transformation: add/update the `winisland-antigravity` definition.
pub fn install_antigravity_hooks(existing: Option<&str>, helper_path: &str) -> Result<HookMutation, AdapterError> {
    let helper = normalize_helper_path(helper_path);
    if helper.is_empty() {
        return Err(AdapterError::MissingHelper);
    }
    let previous_value: Option<Value> = existing.and_then(|text| serde_json::from_str(text).ok());
    let mut root = parse_root(existing)?;
    if let Some(current) = root.get(MANAGED_NAME) {
        if !definition_is_ours(current) {
            return Err(AdapterError::Conflict(format!(
                "existing `{MANAGED_NAME}` definition is not owned by WinIsland"
            )));
        }
    }
    let definition = managed_definition(&helper);
    root.insert(MANAGED_NAME.to_string(), definition.clone());
    let new_value = Value::Object(root.clone());
    if previous_value.as_ref() == Some(&new_value) {
        return Ok(HookMutation {
            contents: existing.map(str::to_string),
            changed: false,
            installed: true,
            events: managed_event_names(),
        });
    }
    Ok(HookMutation {
        contents: Some(serialize_root(&root)?),
        changed: true,
        installed: true,
        events: managed_event_names(),
    })
}

/// Pure transformation: remove only the `winisland-antigravity` definition.
pub fn uninstall_antigravity_hooks(existing: Option<&str>) -> Result<HookMutation, AdapterError> {
    let Some(text) = existing else {
        return Ok(HookMutation { contents: None, changed: false, installed: false, events: Vec::new() });
    };
    if text.trim().is_empty() {
        return Ok(HookMutation { contents: None, changed: false, installed: false, events: Vec::new() });
    }
    let mut root = parse_root(Some(text))?;
    let Some(current) = root.get(MANAGED_NAME) else {
        return Ok(HookMutation { contents: Some(text.to_string()), changed: false, installed: false, events: Vec::new() });
    };
    if !definition_is_ours(current) {
        return Err(AdapterError::Conflict(format!(
            "existing `{MANAGED_NAME}` definition is not owned by WinIsland"
        )));
    }
    root.remove(MANAGED_NAME);
    if root.is_empty() {
        return Ok(HookMutation { contents: None, changed: true, installed: false, events: Vec::new() });
    }
    Ok(HookMutation { contents: Some(serialize_root(&root)?), changed: true, installed: false, events: Vec::new() })
}

fn managed_event_names() -> Vec<String> {
    MANAGED_EVENTS.iter().map(|(event, _)| (*event).to_string()).collect()
}

/// Inspect Antigravity's hooks.json without modifying it.
pub fn inspect_antigravity_hooks(existing: Option<&str>, helper_path: &str) -> HookInspection {
    let mut result = HookInspection::default();
    let helper = normalize_helper_path(helper_path);
    let Ok(root) = parse_root(existing) else { return result };
    if let Some(current) = root.get(MANAGED_NAME) {
        if definition_is_ours(current) {
            result.installed = true;
            if let Some(obj) = current.as_object() {
                result.events = MANAGED_EVENTS
                    .iter()
                    .map(|(event, _)| (*event).to_string())
                    .filter(|event| obj.contains_key(event))
                    .collect();
            }
            if !helper.is_empty() {
                result.up_to_date = *current == managed_definition(&helper);
                for (event, _) in MANAGED_EVENTS {
                    if !current.as_object().map(|o| o.contains_key(*event)).unwrap_or(false) {
                        result.missing_events.push((*event).to_string());
                    }
                }
                if result.installed && !result.up_to_date && result.missing_events.is_empty() {
                    result.outdated_events = result.events.clone();
                }
            }
        }
    }
    result.other_handlers = root.keys().filter(|key| key.as_str() != MANAGED_NAME).count();
    result
}

pub fn install_antigravity_hooks_file(path: &Path, helper_path: &str) -> Result<HookMutation, AdapterError> {
    let existing = read_optional(path)?;
    let mutation = install_antigravity_hooks(existing.as_deref(), helper_path)?;
    if mutation.changed {
        write_with_backup(path, mutation.contents.as_deref())?;
    }
    Ok(mutation)
}

pub fn uninstall_antigravity_hooks_file(path: &Path) -> Result<HookMutation, AdapterError> {
    let existing = read_optional(path)?;
    let mutation = uninstall_antigravity_hooks(existing.as_deref())?;
    if mutation.changed {
        write_with_backup(path, mutation.contents.as_deref())?;
    }
    Ok(mutation)
}

#[cfg(test)]
mod tests {
    use super::*;

    const HELPER: &str = r"C:\Program Files\WinIsland\winisland-hook.exe";

    fn other_definition() -> Value {
        json!({
            "enabled": true,
            "PreToolUse": [{ "matcher": "*", "hooks": [{ "type": "command", "command": "open-island-hooks --source antigravity" }] }]
        })
    }

    #[test]
    fn definition_shape_matches_antigravity_schema() {
        let def = managed_definition(HELPER);
        assert_eq!(def["enabled"], true);
        // Plain list events.
        for event in ["SessionStart", "PreInvocation", "Stop"] {
            let items = def[event].as_array().unwrap();
            assert_eq!(items.len(), 1);
            assert_eq!(items[0]["type"], "command");
            assert_eq!(items[0]["timeout"], 5);
            assert_eq!(
                items[0]["command"],
                format!("\"{HELPER}\" --source antigravity --event {event}")
            );
            assert!(items[0].get("hooks").is_none());
        }
        // Matcher-group events.
        for event in ["PreToolUse", "PostToolUse"] {
            let groups = def[event].as_array().unwrap();
            assert_eq!(groups[0]["matcher"], "*");
            let handler = &groups[0]["hooks"][0];
            assert_eq!(handler["type"], "command");
            assert_eq!(handler["timeout"], 5);
            assert_eq!(handler["command"], format!("\"{HELPER}\" --source antigravity --event {event}"));
        }
        assert!(definition_is_ours(&def));
        assert!(!definition_is_ours(&other_definition()));
    }

    #[test]
    fn install_creates_file_and_preserves_other_definitions() {
        let fresh = install_antigravity_hooks(None, HELPER).unwrap();
        assert!(fresh.changed && fresh.installed);
        let root: Value = serde_json::from_str(fresh.contents.as_ref().unwrap()).unwrap();
        assert!(root[MANAGED_NAME].is_object());
        assert_eq!(root.as_object().unwrap().len(), 1);

        let existing = serde_json::to_string_pretty(&json!({ "user-hooks": other_definition(), "another": { "enabled": false } })).unwrap();
        let merged = install_antigravity_hooks(Some(&existing), HELPER).unwrap();
        assert!(merged.changed);
        let root: Value = serde_json::from_str(merged.contents.as_ref().unwrap()).unwrap();
        assert_eq!(root["user-hooks"], other_definition());
        assert_eq!(root["another"]["enabled"], false);
        assert!(definition_is_ours(&root[MANAGED_NAME]));
    }

    #[test]
    fn install_is_idempotent_and_updates_moved_helper() {
        let first = install_antigravity_hooks(None, HELPER).unwrap();
        let again = install_antigravity_hooks(first.contents.as_deref(), HELPER).unwrap();
        assert!(!again.changed);
        assert_eq!(again.contents, first.contents);
        let moved = install_antigravity_hooks(first.contents.as_deref(), r"C:\Tools\winisland-hook.exe").unwrap();
        assert!(moved.changed);
        let root: Value = serde_json::from_str(moved.contents.as_ref().unwrap()).unwrap();
        assert!(root[MANAGED_NAME]["Stop"][0]["command"].as_str().unwrap().contains(r"C:\Tools\winisland-hook.exe"));
    }

    #[test]
    fn conflicting_or_foreign_definition_is_refused() {
        let customized = json!({
            "winisland-antigravity": {
                "enabled": true,
                "Stop": [{ "type": "command", "command": "custom.exe --do-something" }]
            }
        })
        .to_string();
        let err = install_antigravity_hooks(Some(&customized), HELPER).unwrap_err();
        assert!(matches!(err, AdapterError::Conflict(_)));
        let err = uninstall_antigravity_hooks(Some(&customized)).unwrap_err();
        assert!(matches!(err, AdapterError::Conflict(_)));
        // Unknown extra key inside our-looking definition also means it's not ours.
        let extra_key = json!({
            "winisland-antigravity": {
                "enabled": true,
                "PreInvocation": [{ "type": "command", "command": "\"winisland-hook.exe\" --source antigravity --event PreInvocation" }],
                "MyCustomEvent": [{ "type": "command", "command": "evil.exe" }]
            }
        })
        .to_string();
        assert!(install_antigravity_hooks(Some(&extra_key), HELPER).is_err());
        assert!(!definition_is_ours(&json!({ "enabled": true })));
        assert!(!definition_is_ours(&json!("nope")));
    }

    #[test]
    fn install_accepts_older_owned_definition_with_fewer_events() {
        let older = json!({
            "winisland-antigravity": {
                "enabled": true,
                "PreInvocation": [{ "type": "command", "command": "\"C:\\old\\winisland-hook.exe\" --source antigravity --event PreInvocation" }]
            }
        })
        .to_string();
        let upgraded = install_antigravity_hooks(Some(&older), HELPER).unwrap();
        assert!(upgraded.changed);
        let root: Value = serde_json::from_str(upgraded.contents.as_ref().unwrap()).unwrap();
        assert_eq!(root[MANAGED_NAME], managed_definition(HELPER));
    }

    #[test]
    fn uninstall_removes_only_our_definition_and_deletes_empty_file() {
        let existing = json!({ "user-hooks": other_definition() }).to_string();
        let installed = install_antigravity_hooks(Some(&existing), HELPER).unwrap();
        let removed = uninstall_antigravity_hooks(installed.contents.as_deref()).unwrap();
        assert!(removed.changed && !removed.installed);
        let root: Value = serde_json::from_str(removed.contents.as_ref().unwrap()).unwrap();
        let expected: Value = serde_json::from_str(&existing).unwrap();
        assert_eq!(root, expected);

        let only_ours = install_antigravity_hooks(None, HELPER).unwrap();
        let removed = uninstall_antigravity_hooks(only_ours.contents.as_deref()).unwrap();
        assert_eq!(removed.contents, None);
        assert!(removed.changed);
        let missing = uninstall_antigravity_hooks(None).unwrap();
        assert!(!missing.changed);
        // Uninstalling when our key is absent leaves the file untouched.
        let foreign_only = json!({ "user-hooks": other_definition() }).to_string();
        let untouched = uninstall_antigravity_hooks(Some(&foreign_only)).unwrap();
        assert!(!untouched.changed);
        assert_eq!(untouched.contents.as_deref(), Some(foreign_only.as_str()));
    }

    #[test]
    fn hujson_files_are_left_untouched() {
        for text in [
            "{\n  // my comment\n  \"user-hooks\": { \"enabled\": true }\n}",
            "{ \"user-hooks\": { \"enabled\": true }, }",
            "not json",
            "[]",
        ] {
            assert!(install_antigravity_hooks(Some(text), HELPER).is_err(), "{text}");
            assert!(uninstall_antigravity_hooks(Some(text)).is_err(), "{text}");
            let info = inspect_antigravity_hooks(Some(text), HELPER);
            assert!(!info.installed);
        }
        assert!(install_antigravity_hooks(None, " ").is_err());
    }

    #[test]
    fn inspection_reports_states() {
        let empty = inspect_antigravity_hooks(None, HELPER);
        assert!(!empty.installed && !empty.up_to_date && empty.missing_events.is_empty());

        let existing = json!({ "user-hooks": other_definition(), "second": { "enabled": false } }).to_string();
        let installed = install_antigravity_hooks(Some(&existing), HELPER).unwrap();
        let info = inspect_antigravity_hooks(installed.contents.as_deref(), HELPER);
        assert!(info.installed && info.up_to_date);
        assert_eq!(info.events.len(), MANAGED_EVENTS.len());
        assert_eq!(info.other_handlers, 2);

        let moved = inspect_antigravity_hooks(installed.contents.as_deref(), r"D:\Other\winisland-hook.exe");
        assert!(moved.installed && !moved.up_to_date);
        assert!(!moved.outdated_events.is_empty());
    }

    #[test]
    fn file_operations_write_backup_and_cleanup() {
        let dir = crate::test_support::temp_dir("antigravity-hooks");
        let path = dir.join(".gemini").join("config").join("hooks.json");
        let fresh = install_antigravity_hooks_file(&path, HELPER).unwrap();
        assert!(fresh.changed && path.exists());
        // Existing user file → backup written.
        let existing = json!({ "user-hooks": other_definition() }).to_string();
        std::fs::write(&path, &existing).unwrap();
        install_antigravity_hooks_file(&path, HELPER).unwrap();
        let backup = path.with_extension("json.winisland.bak");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), existing);
        assert!(serde_json::from_str::<Value>(&std::fs::read_to_string(&path).unwrap()).unwrap()[MANAGED_NAME].is_object());
        // Uninstall keeps the user's definition.
        uninstall_antigravity_hooks_file(&path).unwrap();
        let root: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
        let expected: Value = serde_json::from_str(&existing).unwrap();
        assert_eq!(root, expected);
        // Removing our definition only deletes the file.
        std::fs::remove_file(&path).unwrap();
        install_antigravity_hooks_file(&path, HELPER).unwrap();
        uninstall_antigravity_hooks_file(&path).unwrap();
        assert!(!path.exists());
    }
}
