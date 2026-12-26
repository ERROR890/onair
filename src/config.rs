//! Configuration: `<home>/config.toml`.

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::presets::normalize_process;

pub const CONFIG_FILE: &str = "config.toml";
pub const DEFAULT_INTERVAL_MS: u64 = 2000;
pub const MIN_INTERVAL_MS: u64 = 250;
pub const MAX_INTERVAL_MS: u64 = 60_000;
pub const DEFAULT_IDLE_CLEAR_SECONDS: u64 = 900;
pub const MAX_IDLE_CLEAR_SECONDS: u64 = 7 * 24 * 60 * 60;
pub const CLIENT_ID_ENV: &str = "ONAIR_CLIENT_ID";

/// The commented example written by `onair init`.
pub const INIT_TEMPLATE: &str = r#"# onair configuration

# Discord Application ID. Create an application at
# https://discord.com/developers/applications and paste its Application ID here.
# The ONAIR_CLIENT_ID environment variable overrides this value.
client_id = ""

# How often the foreground window is checked, in milliseconds (250 to 60000).
interval_ms = 2000

# Clear your Discord status after this many seconds without keyboard or mouse
# input. 0 turns this off.
idle_clear_seconds = 900

# Hide your status while any of these processes is running, for example
# ["obs64", "zoom"]. Process names only, without ".exe".
paused_when_running = []

# Preset ids to turn off. The built-in ids are listed by "onair presets".
disabled = []

# Optional: override the Discord IPC path. Leave empty to find Discord yourself.
ipc_path = ""

# Priority overrides (0 to 100). Higher priorities win when several presets
# match. Without an override, the preset's kind decides:
#   game 80, video 60, music 40, other 20.
# [priorities]
# "youtube-music" = 70
"#;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub client_id: String,
    pub interval_ms: u64,
    pub idle_clear_seconds: u64,
    pub paused_when_running: Vec<String>,
    pub disabled: Vec<String>,
    pub priorities: BTreeMap<String, u8>,
    pub ipc_path: String,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            client_id: String::new(),
            interval_ms: DEFAULT_INTERVAL_MS,
            idle_clear_seconds: DEFAULT_IDLE_CLEAR_SECONDS,
            paused_when_running: Vec::new(),
            disabled: Vec::new(),
            priorities: BTreeMap::new(),
            ipc_path: String::new(),
        }
    }
}

/// Validated configuration used by the rest of the program.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Settings {
    pub client_id: String,
    pub interval: Duration,
    pub idle_clear_seconds: u64,
    pub paused_when_running: BTreeSet<String>,
    pub disabled: BTreeSet<String>,
    pub priorities: BTreeMap<String, u8>,
    pub ipc_path: Option<PathBuf>,
}

impl Settings {
    pub fn interval_ms(&self) -> u64 {
        self.interval.as_millis() as u64
    }
}

/// Reads `<home>/config.toml`. A missing file is not an error.
pub fn load(home: &Path) -> Result<Option<Config>, String> {
    let path = home.join(CONFIG_FILE);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("config.toml: cannot read file: {err}")),
    };
    toml::from_str::<Config>(&text)
        .map(Some)
        .map_err(|err| format!("config.toml: {}", err.message()))
}

fn check_client_id(value: &str, origin: &str) -> Result<String, String> {
    let value = value.trim();
    if value.is_empty() {
        return Ok(String::new());
    }
    if !value.chars().all(|c| c.is_ascii_digit()) || !(15..=25).contains(&value.len()) {
        return Err(format!(
            "{origin} must be the numeric Discord Application ID (15 to 25 digits), got '{value}'"
        ));
    }
    Ok(value.to_string())
}

impl Config {
    /// Checks every field and resolves the environment override for
    /// `client_id`. `env_client_id` is the value of `ONAIR_CLIENT_ID`, if set.
    pub fn resolve(&self, env_client_id: Option<&str>) -> Result<Settings, Vec<String>> {
        let mut errors = Vec::new();

        if !(MIN_INTERVAL_MS..=MAX_INTERVAL_MS).contains(&self.interval_ms) {
            errors.push(format!(
                "config.toml: interval_ms must be between {MIN_INTERVAL_MS} and {MAX_INTERVAL_MS}, got {}",
                self.interval_ms
            ));
        }
        if self.idle_clear_seconds > MAX_IDLE_CLEAR_SECONDS {
            errors.push(format!(
                "config.toml: idle_clear_seconds must be 0 or at most {MAX_IDLE_CLEAR_SECONDS}, got {}",
                self.idle_clear_seconds
            ));
        }

        let mut client_id = match check_client_id(&self.client_id, "config.toml: client_id") {
            Ok(value) => value,
            Err(err) => {
                errors.push(err);
                String::new()
            }
        };
        if let Some(env) = env_client_id.map(str::trim).filter(|v| !v.is_empty()) {
            match check_client_id(env, CLIENT_ID_ENV) {
                Ok(value) => client_id = value,
                Err(err) => errors.push(err),
            }
        }

        let mut paused_when_running = BTreeSet::new();
        for raw in &self.paused_when_running {
            if raw.contains(['/', '\\']) {
                errors.push(format!(
                    "config.toml: paused_when_running entry '{raw}' must be a process name, not a path"
                ));
                continue;
            }
            let name = normalize_process(raw);
            if name.is_empty() {
                errors
                    .push("config.toml: paused_when_running contains an empty process name".into());
            } else {
                paused_when_running.insert(name);
            }
        }

        let mut disabled = BTreeSet::new();
        for raw in &self.disabled {
            let id = raw.trim();
            if id.is_empty() {
                errors.push("config.toml: disabled contains an empty preset id".into());
            } else {
                disabled.insert(id.to_string());
            }
        }

        let mut priorities = BTreeMap::new();
        for (id, priority) in &self.priorities {
            let id = id.trim();
            if id.is_empty() {
                errors.push("config.toml: priorities contains an empty preset id".into());
            } else if *priority > 100 {
                errors.push(format!(
                    "config.toml: priorities.{id} must be between 0 and 100, got {priority}"
                ));
            } else {
                priorities.insert(id.to_string(), *priority);
            }
        }

        let ipc_path = {
            let trimmed = self.ipc_path.trim();
            if trimmed.is_empty() {
                None
            } else {
                Some(PathBuf::from(trimmed))
            }
        };

        if !errors.is_empty() {
            return Err(errors);
        }
        Ok(Settings {
            client_id,
            interval: Duration::from_millis(self.interval_ms),
            idle_clear_seconds: self.idle_clear_seconds,
            paused_when_running,
            disabled,
            priorities,
            ipc_path,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_are_sane() {
        let config = Config::default();
        let settings = config.resolve(None).unwrap();
        assert_eq!(settings.interval, Duration::from_millis(2000));
        assert_eq!(settings.idle_clear_seconds, 900);
        assert!(settings.client_id.is_empty());
        assert!(settings.ipc_path.is_none());
        assert!(settings.paused_when_running.is_empty());
    }

    #[test]
    fn init_template_parses_to_the_defaults() {
        let config: Config = toml::from_str(INIT_TEMPLATE).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn resolves_environment_client_id() {
        let config = Config {
            client_id: "111111111111111111".into(),
            ..Config::default()
        };
        let from_config = config.resolve(None).unwrap();
        assert_eq!(from_config.client_id, "111111111111111111");
        let from_env = config.resolve(Some(" 222222222222222222 ")).unwrap();
        assert_eq!(from_env.client_id, "222222222222222222");
        let blank_env = config.resolve(Some("   ")).unwrap();
        assert_eq!(blank_env.client_id, "111111111111111111");
    }

    #[test]
    fn normalizes_process_lists_and_reads_priorities() {
        let config: Config = toml::from_str(
            r#"
client_id = "123456789012345678"
interval_ms = 500
idle_clear_seconds = 0
paused_when_running = ["OBS64.exe", "zoom", "zoom"]
disabled = ["mpv", "vlc"]
ipc_path = "\\\\.\\pipe\\custom-discord"

[priorities]
youtube = 95
"#,
        )
        .unwrap();
        let settings = config.resolve(None).unwrap();
        assert_eq!(settings.interval_ms(), 500);
        assert_eq!(settings.idle_clear_seconds, 0);
        assert_eq!(
            settings
                .paused_when_running
                .iter()
                .cloned()
                .collect::<Vec<_>>(),
            vec!["obs64".to_string(), "zoom".to_string()]
        );
        assert_eq!(settings.disabled.len(), 2);
        assert_eq!(settings.priorities["youtube"], 95);
        assert_eq!(
            settings.ipc_path.unwrap().to_string_lossy(),
            "\\\\.\\pipe\\custom-discord"
        );
    }

    #[test]
    fn reports_every_problem_at_once() {
        let config: Config = toml::from_str(
            r#"
client_id = "not-a-number"
interval_ms = 10
idle_clear_seconds = 999999999
paused_when_running = ["", "C:\\Program Files\\obs64.exe"]
disabled = [""]

[priorities]
youtube = 150
"#,
        )
        .unwrap();
        let errors = config.resolve(Some("abc")).unwrap_err();
        let joined = errors.join("\n");
        for needle in [
            "interval_ms",
            "idle_clear_seconds",
            "client_id",
            "ONAIR_CLIENT_ID",
            "process name",
            "empty preset id",
            "priorities.youtube",
        ] {
            assert!(joined.contains(needle), "missing '{needle}' in:\n{joined}");
        }
    }

    #[test]
    fn rejects_unknown_keys() {
        let err = toml::from_str::<Config>("intervall_ms = 1000").unwrap_err();
        assert!(err.message().contains("intervall_ms"));
    }

    #[test]
    fn load_handles_missing_and_present_files() {
        let home = std::env::temp_dir().join(format!("onair-config-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        assert!(load(&home).unwrap().is_none());
        fs::write(home.join(CONFIG_FILE), INIT_TEMPLATE).unwrap();
        assert_eq!(load(&home).unwrap().unwrap(), Config::default());
        fs::write(home.join(CONFIG_FILE), "client_id = [").unwrap();
        assert!(load(&home).unwrap_err().contains("config.toml"));
        let _ = fs::remove_dir_all(&home);
    }
}
