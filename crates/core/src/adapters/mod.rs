//! Agent integration management: hook installers, health inspection and
//! local usage sources.
//!
//! All transformation functions are pure (`existing -> mutation`) so they can
//! be exhaustively unit-tested; file helpers add backups and atomic writes on
//! top. WinIsland only ever owns entries whose command references
//! `winisland-hook`; every other user hook is preserved byte-for-byte
//! semantically.

pub mod antigravity_hooks;
pub mod antigravity_usage;
pub mod codex_hooks;
pub mod dsh_cost;
pub mod rollout;

use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum AdapterError {
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("invalid hook configuration: {0}")]
    InvalidConfig(String),
    #[error("existing definition conflicts with WinIsland: {0}")]
    Conflict(String),
    #[error("helper path is empty")]
    MissingHelper,
}

/// Result of an install / uninstall transformation. `contents == None` means
/// the configuration file should be removed (it only contained our entries).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct HookMutation {
    pub contents: Option<String>,
    pub changed: bool,
    pub installed: bool,
    #[serde(default)]
    pub events: Vec<String>,
}

/// Health of the WinIsland-managed hook definition in one agent's config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct HookInspection {
    pub installed: bool,
    pub up_to_date: bool,
    #[serde(default)]
    pub events: Vec<String>,
    #[serde(default)]
    pub missing_events: Vec<String>,
    #[serde(default)]
    pub outdated_events: Vec<String>,
    /// Number of non-WinIsland handlers (Codex) or definitions (Antigravity) found.
    #[serde(default)]
    pub other_handlers: usize,
}

pub(crate) fn normalize_helper_path(helper_path: &str) -> String {
    helper_path.trim().trim_matches('"').to_string()
}

/// Quote an executable path for a command line (double quotes work in both
/// cmd.exe and PowerShell when the path contains spaces or non-ASCII).
pub(crate) fn quote_exe(helper_path: &str) -> String {
    let normalized = normalize_helper_path(helper_path).replace('/', "\\");
    format!("\"{normalized}\"")
}

fn read_optional(path: &Path) -> Result<Option<String>, AdapterError> {
    match std::fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(AdapterError::Io(err)),
    }
}

/// Write `contents` (or delete the file when `None`) atomically, keeping a
/// `.winisland.bak` copy of the previous file next to it when it changes.
fn write_with_backup(path: &Path, contents: Option<&str>) -> Result<(), AdapterError> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent)?;
        }
    }
    let existing = read_optional(path)?;
    match contents {
        Some(new_text) => {
            if existing.as_deref() == Some(new_text) {
                return Ok(());
            }
            if let Some(old) = &existing {
                let backup = path.with_extension(format!(
                    "{}.winisland.bak",
                    path.extension().and_then(|e| e.to_str()).unwrap_or("json")
                ));
                std::fs::write(&backup, old)?;
            }
            let tmp = path.with_extension(format!(
                "{}.winisland.tmp",
                path.extension().and_then(|e| e.to_str()).unwrap_or("json")
            ));
            std::fs::write(&tmp, new_text)?;
            std::fs::rename(&tmp, path)?;
        }
        None => {
            if let Some(old) = &existing {
                let backup = path.with_extension(format!(
                    "{}.winisland.bak",
                    path.extension().and_then(|e| e.to_str()).unwrap_or("json")
                ));
                let _ = std::fs::write(&backup, old);
                std::fs::remove_file(path)?;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn quote_helper_paths_with_spaces() {
        assert_eq!(quote_exe(r"C:\Program Files\WinIsland\winisland-hook.exe"), r#""C:\Program Files\WinIsland\winisland-hook.exe""#);
        assert_eq!(quote_exe("C:/tools/winisland-hook.exe"), r#""C:\tools\winisland-hook.exe""#);
        assert_eq!(normalize_helper_path(" \"C:\\a b\\h.exe\" "), r"C:\a b\h.exe");
    }

    #[test]
    fn file_writes_keep_backup_and_delete_when_empty() {
        let dir = crate::test_support::temp_dir("adapter-files");
        let path = dir.join("hooks.json");
        write_with_backup(&path, Some("{\"hooks\":{}}\n")).unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"hooks\":{}}\n");
        write_with_backup(&path, Some("{\"hooks\":{\"Stop\":[]}}\n")).unwrap();
        let backup = path.with_extension("json.winisland.bak");
        assert_eq!(std::fs::read_to_string(&backup).unwrap(), "{\"hooks\":{}}\n");
        // Same contents → no-op.
        write_with_backup(&path, Some("{\"hooks\":{\"Stop\":[]}}\n")).unwrap();
        write_with_backup(&path, None).unwrap();
        assert!(!path.exists());
    }

    #[test]
    fn reading_missing_file_is_none() {
        let dir = crate::test_support::temp_dir("adapter-missing");
        assert_eq!(read_optional(&dir.join("nope.json")).unwrap(), None);
    }
}
