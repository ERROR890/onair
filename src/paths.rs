//! Where things live on disk and what time it is.

use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::config::CLIENT_ID_ENV;

/// The folder holding `config.toml`, `presences/` and `state.json`.
///
/// `ONAIR_HOME` wins, then `%APPDATA%\onair` on Windows,
/// `$XDG_CONFIG_HOME/onair` or `~/.config/onair` elsewhere.
pub fn default_home() -> PathBuf {
    if let Some(value) = std::env::var_os("ONAIR_HOME") {
        if !value.is_empty() {
            return PathBuf::from(value);
        }
    }
    #[cfg(windows)]
    if let Some(value) = std::env::var_os("APPDATA") {
        if !value.is_empty() {
            return PathBuf::from(value).join("onair");
        }
    }
    #[cfg(not(windows))]
    if let Some(value) = std::env::var_os("XDG_CONFIG_HOME") {
        if !value.is_empty() {
            return PathBuf::from(value).join("onair");
        }
    }
    if let Some(value) = std::env::var_os("HOME") {
        if !value.is_empty() {
            return PathBuf::from(value).join(".config").join("onair");
        }
    }
    PathBuf::from(".onair")
}

/// The environment override for the Discord application id, if it is set and
/// not blank.
pub fn env_client_id() -> Option<String> {
    std::env::var(CLIENT_ID_ENV)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// Milliseconds since the Unix epoch.
pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn now_ms_is_a_plausible_epoch() {
        let now = now_ms();
        // After 2024 and before the year 2200.
        assert!(now > 1_700_000_000_000);
        assert!(now < 7_258_118_400_000);
    }

    #[test]
    fn default_home_ends_with_onair() {
        let home = default_home();
        assert_eq!(home.file_name().unwrap(), "onair");
    }
}
