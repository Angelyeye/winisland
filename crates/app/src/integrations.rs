//! Integration status / install / uninstall orchestration for the settings UI.
//!
//! The pure config transformations live in `winisland_core::adapters`; this
//! module resolves real paths on this machine and returns UI-ready reports.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use winisland_core::adapters::antigravity_hooks;
use winisland_core::adapters::codex_hooks::{self};
use winisland_core::adapters::{AdapterError, HookInspection};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Capabilities {
    pub approvals: bool,
    pub questions: bool,
    pub plans: bool,
    pub usage: bool,
    pub jump: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationStatus {
    pub agent: String,
    pub display_name: String,
    /// An installation of the agent (or its config directory) was found.
    pub detected: bool,
    pub executable: Option<String>,
    pub config_path: String,
    pub config_exists: bool,
    /// WinIsland can install/uninstall the hooks itself.
    pub installable: bool,
    pub installed: bool,
    pub up_to_date: bool,
    pub events: Vec<String>,
    pub missing_events: Vec<String>,
    pub outdated_events: Vec<String>,
    pub other_handlers: usize,
    pub helper_path: String,
    pub helper_exists: bool,
    pub needs_trust: bool,
    pub note: Option<String>,
    pub capabilities: Capabilities,
    pub managed_by: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IntegrationActionResult {
    pub ok: bool,
    pub message: String,
    pub changed: bool,
    pub status: Option<IntegrationStatus>,
}

/// Locate `winisland-hook.exe`: env override → next to the app exe → `binaries/`.
pub fn resolve_helper_path() -> PathBuf {
    if let Ok(custom) = std::env::var("WINISLAND_HELPER") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            for candidate in [dir.join("winisland-hook.exe"), dir.join("binaries").join("winisland-hook.exe")] {
                if candidate.is_file() {
                    return candidate;
                }
            }
            // Development layout: target/debug/winisland.exe + target/debug/winisland-hook.exe
            return dir.join("winisland-hook.exe");
        }
    }
    PathBuf::from("winisland-hook.exe")
}

fn find_in_path(file_name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(file_name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn user_profile() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_default()
}

fn local_app_data() -> PathBuf {
    std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_default()
}

fn read_config(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn hook_status(
    agent: &str,
    display_name: &str,
    detected: bool,
    executable: Option<PathBuf>,
    config_path: &Path,
    inspection: HookInspection,
    helper: &Path,
    helper_exists: bool,
    invalid_note: Option<String>,
    capabilities: Capabilities,
) -> IntegrationStatus {
    let config_exists = config_path.is_file();
    IntegrationStatus {
        agent: agent.to_string(),
        display_name: display_name.to_string(),
        detected,
        executable: executable.map(|p| p.to_string_lossy().to_string()),
        config_path: config_path.to_string_lossy().to_string(),
        config_exists,
        installable: true,
        installed: inspection.installed,
        up_to_date: inspection.up_to_date,
        events: inspection.events,
        missing_events: inspection.missing_events,
        outdated_events: inspection.outdated_events,
        other_handlers: inspection.other_handlers,
        helper_path: helper.to_string_lossy().to_string(),
        helper_exists,
        needs_trust: agent == "codex" && inspection.installed,
        note: invalid_note,
        capabilities,
        managed_by: "hooks".to_string(),
    }
}

pub fn codex_status(helper: &Path) -> IntegrationStatus {
    let codex_home = codex_hooks::default_codex_home();
    let config_path = codex_hooks::codex_hooks_path(&codex_home);
    let helper_string = helper.to_string_lossy().to_string();
    let helper_exists = helper.is_file();
    let existing = read_config(&config_path);
    let invalid = existing.as_deref().and_then(|text| {
        if text.trim().is_empty() {
            return None;
        }
        serde_json::from_str::<serde_json::Value>(text).err().map(|err| {
            format!("hooks.json 不是纯 JSON（含注释或尾逗号），WinIsland 不会改动它：{err}")
        })
    });
    let inspection = codex_hooks::inspect_codex_hooks(existing.as_deref(), &helper_string);
    let executable = find_in_path("codex.exe")
        .or_else(|| find_in_path("codex.cmd"))
        .or_else(|| {
            let candidate = local_app_data().join("Programs").join("codex").join("codex.exe");
            candidate.is_file().then_some(candidate)
        });
    let detected = codex_home.is_dir() || executable.is_some();
    hook_status(
        "codex",
        "Codex",
        detected,
        executable,
        &config_path,
        inspection,
        helper,
        helper_exists,
        invalid,
        Capabilities { approvals: true, questions: false, plans: false, usage: true, jump: true },
    )
}

pub fn antigravity_status(helper: &Path) -> IntegrationStatus {
    let config_path = antigravity_hooks::default_antigravity_hooks_path();
    let helper_string = helper.to_string_lossy().to_string();
    let helper_exists = helper.is_file();
    let existing = read_config(&config_path);
    let invalid = existing.as_deref().and_then(|text| {
        if text.trim().is_empty() {
            return None;
        }
        serde_json::from_str::<serde_json::Value>(text)
            .err()
            .map(|err| format!("Antigravity hooks.json 含注释/非法 JSON，WinIsland 不会改动它：{err}"))
    });
    let inspection = antigravity_hooks::inspect_antigravity_hooks(existing.as_deref(), &helper_string);
    let executable = find_in_path("agy.exe").or_else(|| {
        let candidate = local_app_data().join("Programs").join("Antigravity").join("Antigravity.exe");
        candidate.is_file().then_some(candidate)
    });
    let detected = user_profile().join(".gemini").is_dir() || executable.is_some();
    hook_status(
        "antigravity",
        "Antigravity",
        detected,
        executable,
        &config_path,
        inspection,
        helper,
        helper_exists,
        invalid,
        Capabilities { approvals: false, questions: false, plans: false, usage: false, jump: true },
    )
}

pub fn dsh_status(data_dir: &Path, helper: &Path) -> IntegrationStatus {
    let detected = user_profile().join(".dsh").is_dir();
    let generated = data_dir.join("dsh-plugin");
    let config_path = generated.join("config.json");
    let installed = config_path.is_file();
    IntegrationStatus {
        agent: "dsh".to_string(),
        display_name: "DeepSeek Harness".to_string(),
        detected,
        executable: None,
        config_path: generated.to_string_lossy().to_string(),
        config_exists: config_path.is_file(),
        installable: false,
        installed,
        up_to_date: installed,
        events: Vec::new(),
        missing_events: Vec::new(),
        outdated_events: Vec::new(),
        other_handlers: 0,
        helper_path: helper.to_string_lossy().to_string(),
        helper_exists: helper.is_file(),
        needs_trust: false,
        note: Some(
            "DeepSeek Harness 通过 Cordis 插件接入：在 packages/dsh-plugin 运行 prepare.mjs 生成插件目录，再用 dsh plugin add 安装并重启 profile。"
                .to_string(),
        ),
        capabilities: Capabilities { approvals: true, questions: true, plans: false, usage: false, jump: true },
        managed_by: "plugin".to_string(),
    }
}

pub fn all(data_dir: &Path) -> Vec<IntegrationStatus> {
    let helper = resolve_helper_path();
    vec![codex_status(&helper), antigravity_status(&helper), dsh_status(data_dir, &helper)]
}

fn adapter_message(err: &AdapterError) -> String {
    match err {
        AdapterError::InvalidConfig(message) => format!("配置未被改动：{message}"),
        AdapterError::Conflict(message) => format!("拒绝覆盖：{message}"),
        AdapterError::MissingHelper => "找不到 winisland-hook.exe，无法安装 hooks".to_string(),
        AdapterError::Io(err) => format!("读写失败：{err}"),
    }
}

fn target_config(agent: &str) -> Option<(PathBuf, &'static str)> {
    match agent {
        "codex" => Some((codex_hooks::codex_hooks_path(&codex_hooks::default_codex_home()), "Codex")),
        "antigravity" => Some((antigravity_hooks::default_antigravity_hooks_path(), "Antigravity")),
        _ => None,
    }
}

fn status_for(agent: &str, data_dir: &Path) -> Option<IntegrationStatus> {
    let helper = resolve_helper_path();
    match agent {
        "codex" => Some(codex_status(&helper)),
        "antigravity" => Some(antigravity_status(&helper)),
        "dsh" => Some(dsh_status(data_dir, &helper)),
        _ => None,
    }
}

pub fn install(agent: &str, data_dir: &Path) -> IntegrationActionResult {
    let helper = resolve_helper_path();
    let helper_string = helper.to_string_lossy().to_string();
    if agent == "dsh" {
        return IntegrationActionResult {
            ok: false,
            message: "DeepSeek Harness 请使用插件安装流程（见说明）".to_string(),
            changed: false,
            status: Some(dsh_status(data_dir, &helper)),
        };
    }
    let Some((path, display)) = target_config(agent) else {
        return IntegrationActionResult { ok: false, message: format!("未知的 Agent：{agent}"), changed: false, status: None };
    };
    if !helper.is_file() {
        return IntegrationActionResult {
            ok: false,
            message: format!("找不到 hook helper：{}。请先构建 winisland-hook.exe。", helper_string),
            changed: false,
            status: status_for(agent, data_dir),
        };
    }
    let result = if agent == "codex" {
        codex_hooks::install_codex_hooks_file(&path, &helper_string)
    } else {
        antigravity_hooks::install_antigravity_hooks_file(&path, &helper_string)
    };
    match result {
        Ok(mutation) => {
            let trust_hint = if agent == "codex" {
                " 请在 Codex 的 /hooks（或桌面版 设置 → Hooks）中信任 WinIsland 的条目。"
            } else {
                " 重启 Antigravity 后生效。"
            };
            IntegrationActionResult {
                ok: true,
                message: if mutation.changed {
                    format!("已为 {display} 安装 WinIsland hooks。{trust_hint}")
                } else {
                    format!("{display} hooks 已是最新，无需改动。{trust_hint}")
                },
                changed: mutation.changed,
                status: status_for(agent, data_dir),
            }
        }
        Err(err) => IntegrationActionResult {
            ok: false,
            message: adapter_message(&err),
            changed: false,
            status: status_for(agent, data_dir),
        },
    }
}

pub fn uninstall(agent: &str, data_dir: &Path) -> IntegrationActionResult {
    let helper = resolve_helper_path();
    if agent == "dsh" {
        return IntegrationActionResult {
            ok: false,
            message: "请在 DeepSeek Harness 中移除插件：dsh plugin --profile <profile> remove @winisland/dsh-plugin".to_string(),
            changed: false,
            status: Some(dsh_status(data_dir, &helper)),
        };
    }
    let Some((path, display)) = target_config(agent) else {
        return IntegrationActionResult { ok: false, message: format!("未知的 Agent：{agent}"), changed: false, status: None };
    };
    let result = if agent == "codex" {
        codex_hooks::uninstall_codex_hooks_file(&path)
    } else {
        antigravity_hooks::uninstall_antigravity_hooks_file(&path)
    };
    match result {
        Ok(mutation) => IntegrationActionResult {
            ok: true,
            message: if mutation.changed {
                format!("已移除 WinIsland 的 {display} hooks；其他用户 hooks 保持不变。")
            } else {
                format!("{display} 中没有需要移除的 WinIsland hooks。")
            },
            changed: mutation.changed,
            status: status_for(agent, data_dir),
        },
        Err(err) => IntegrationActionResult {
            ok: false,
            message: adapter_message(&err),
            changed: false,
            status: status_for(agent, data_dir),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use winisland_core::adapters::antigravity_hooks::MANAGED_NAME as ANTIGRAVITY_MANAGED;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn temp_dir(name: &str) -> PathBuf {
        let unique = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/test-tmp")
            .join(format!("{name}-{}-{unique}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    struct EnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
    }
    impl EnvGuard {
        fn set(&mut self, key: &'static str, value: &std::ffi::OsStr) {
            self.saved.push((key, std::env::var_os(key)));
            std::env::set_var(key, value);
        }
    }
    impl Drop for EnvGuard {
        fn drop(&mut self) {
            for (key, value) in self.saved.drain(..) {
                match value {
                    Some(v) => std::env::set_var(key, v),
                    None => std::env::remove_var(key),
                }
            }
        }
    }

    #[test]
    fn helper_path_is_non_empty() {
        let helper = resolve_helper_path();
        assert!(helper.to_string_lossy().to_lowercase().contains("winisland-hook"));
    }

    #[test]
    fn unknown_agent_is_reported() {
        let dir = temp_dir("integrations-unknown");
        let result = install("unknown-agent", &dir);
        assert!(!result.ok);
        assert!(result.message.contains("unknown-agent"));
        assert!(uninstall("unknown-agent", &dir).status.is_none());
    }

    #[test]
    fn dsh_uses_plugin_flow() {
        let dir = temp_dir("integrations-dsh");
        let status = dsh_status(&dir, &resolve_helper_path());
        assert_eq!(status.agent, "dsh");
        assert!(!status.installable);
        assert!(status.capabilities.approvals && status.capabilities.questions);
        let result = install("dsh", &dir);
        assert!(!result.ok);
        assert!(result.message.contains("插件"));
    }

    #[test]
    fn codex_install_update_uninstall_through_real_paths() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("integrations-codex");
        let codex_home = dir.join("codex-home");
        std::fs::create_dir_all(&codex_home).unwrap();
        let hooks_path = codex_home.join("hooks.json");
        let original = serde_json::json!({
            "description": "keep me",
            "hooks": {
                "PermissionRequest": [
                    { "hooks": [
                        { "type": "command", "command": "other-agent --permission", "commandWindows": "powershell -EncodedCommand AAA", "timeout": 86400 },
                        { "type": "command", "command": "second-agent --permission" }
                    ]}
                ],
                "Stop": [ { "hooks": [{ "type": "command", "command": "other-stop.exe" }] } ]
            }
        });
        std::fs::write(&hooks_path, serde_json::to_string_pretty(&original).unwrap()).unwrap();
        let helper = dir.join("winisland-hook.exe");
        std::fs::write(&helper, b"MZ-placeholder").unwrap();
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut env = EnvGuard { saved: Vec::new() };
        env.set("CODEX_HOME", codex_home.as_os_str());
        env.set("WINISLAND_HELPER", helper.as_os_str());

        // Before install: detected, not installed, other handlers counted.
        let before = codex_status(&helper);
        assert!(before.detected && !before.installed);
        assert_eq!(before.other_handlers, 3);
        assert_eq!(before.config_path, hooks_path.to_string_lossy());
        assert!(before.helper_exists);

        // Install (through the same function the Tauri command calls).
        let installed = install("codex", &data_dir);
        assert!(installed.ok, "{}", installed.message);
        assert!(installed.changed);
        assert!(installed.message.contains("Codex"));
        let status = installed.status.unwrap();
        assert!(status.installed && status.up_to_date && status.needs_trust);
        assert_eq!(status.other_handlers, 3);
        // Backup exists and holds the original bytes.
        let backup = codex_hooks::backup_path(&hooks_path);
        assert_eq!(serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(backup).unwrap()).unwrap(), original);
        // Other handlers still present on disk; our command points at the override helper.
        let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
        let stop_cmds: Vec<&str> = on_disk["hooks"]["Stop"]
            .as_array()
            .unwrap()
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap())
            .filter_map(|h| h["command"].as_str())
            .collect();
        assert!(stop_cmds.contains(&"other-stop.exe"));
        assert!(stop_cmds.iter().any(|c| c.contains("winisland-hook.exe") && c.contains("--source codex")));
        assert_eq!(on_disk["description"], "keep me");
        assert!(on_disk["hooks"]["PermissionRequest"][0]["hooks"][0]["commandWindows"].is_string());

        // Second install is a no-op.
        let again = install("codex", &data_dir);
        assert!(again.ok && !again.changed);

        // Uninstall restores the user's hooks semantically.
        let removed = uninstall("codex", &data_dir);
        assert!(removed.ok, "{}", removed.message);
        assert!(removed.changed);
        let status = removed.status.unwrap();
        assert!(!status.installed);
        assert_eq!(status.other_handlers, 3);
        let restored: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert_eq!(restored, original);

        // Unknown agent shape: non-object json is refused without touching the file.
        std::fs::write(&hooks_path, "[not an object]").unwrap();
        let failed = install("codex", &data_dir);
        assert!(!failed.ok);
        assert_eq!(std::fs::read_to_string(&hooks_path).unwrap(), "[not an object]");
    }

    #[test]
    fn antigravity_install_uninstall_through_real_paths() {
        let _lock = ENV_LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let dir = temp_dir("integrations-antigravity");
        let home = dir.join("home");
        let config_dir = home.join(".gemini").join("config");
        std::fs::create_dir_all(&config_dir).unwrap();
        let hooks_path = config_dir.join("hooks.json");
        let original = serde_json::json!({
            "user-hooks": { "enabled": true, "Stop": [{ "type": "command", "command": "other.exe" }] }
        });
        std::fs::write(&hooks_path, serde_json::to_string_pretty(&original).unwrap()).unwrap();
        let helper = dir.join("winisland-hook.exe");
        std::fs::write(&helper, b"MZ-placeholder").unwrap();
        let data_dir = dir.join("data");
        std::fs::create_dir_all(&data_dir).unwrap();
        let mut env = EnvGuard { saved: Vec::new() };
        env.set("USERPROFILE", home.as_os_str());
        env.set("WINISLAND_HELPER", helper.as_os_str());

        let before = antigravity_status(&helper);
        assert!(before.detected && !before.installed);
        assert_eq!(before.other_handlers, 1);
        assert_eq!(before.config_path, hooks_path.to_string_lossy());

        let installed = install("antigravity", &data_dir);
        assert!(installed.ok, "{}", installed.message);
        assert!(installed.changed);
        let status = installed.status.unwrap();
        assert!(status.installed && status.up_to_date && !status.needs_trust);
        assert_eq!(status.other_handlers, 1);
        let on_disk: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert!(on_disk["user-hooks"]["Stop"][0]["command"] == "other.exe");
        assert!(on_disk[ANTIGRAVITY_MANAGED]["Stop"][0]["command"].as_str().unwrap().contains("--source antigravity"));

        let again = install("antigravity", &data_dir);
        assert!(again.ok && !again.changed);
        let removed = uninstall("antigravity", &data_dir);
        assert!(removed.ok && removed.changed);
        let restored: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(&hooks_path).unwrap()).unwrap();
        assert_eq!(restored, original);
        assert!(!removed.status.unwrap().installed);
    }
}
