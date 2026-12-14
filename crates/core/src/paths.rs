//! Well-known locations shared by the app, the helper and the DSH plugin.

use crate::protocol::pipe_name_for;
use std::path::{Path, PathBuf};

/// Root data directory: `%LOCALAPPDATA%/WinIslandData` (override: `WINISLAND_DATA_DIR`).
///
/// Deliberately separate from the NSIS install directory
/// (`%LOCALAPPDATA%\WinIsland`), so installing/updating/uninstalling the app
/// never mixes binaries with user data.
pub fn data_dir() -> PathBuf {
    if let Ok(custom) = std::env::var("WINISLAND_DATA_DIR") {
        if !custom.trim().is_empty() {
            return PathBuf::from(custom);
        }
    }
    if let Ok(local) = std::env::var("LOCALAPPDATA") {
        if !local.trim().is_empty() {
            return PathBuf::from(local).join("WinIslandData");
        }
    }
    std::env::temp_dir().join("WinIslandData")
}

/// Identity string used to derive the per-user pipe name.
pub fn user_key() -> String {
    let user = std::env::var("USERNAME").unwrap_or_else(|_| "user".to_string());
    let domain = std::env::var("USERDOMAIN").unwrap_or_default();
    let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
    format!("{domain}\\{user}@{computer}")
}

/// Default named pipe name for the current user.
pub fn default_pipe_name() -> String {
    pipe_name_for(&user_key())
}

/// Full Windows pipe path (`\\.\pipe\winisland-<hash>`).
pub fn pipe_path(pipe_name: &str) -> String {
    format!(r"\\.\pipe\{pipe_name}")
}

/// Where the core publishes its loopback port and random token for plugins.
pub fn connection_file(data_dir: &Path) -> PathBuf {
    data_dir.join("connection.json")
}

/// Path of the SQLite database.
pub fn state_db(data_dir: &Path) -> PathBuf {
    data_dir.join("state.db")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_under_the_data_directory() {
        let dir = Path::new(r"C:\Users\x\AppData\Local\WinIsland");
        assert_eq!(connection_file(dir), dir.join("connection.json"));
        assert_eq!(state_db(dir), dir.join("state.db"));
        assert!(pipe_path("winisland-abc").starts_with(r"\\.\pipe\"));
        assert!(default_pipe_name().starts_with("winisland-"));
    }
}
