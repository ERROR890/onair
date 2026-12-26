//! `state.json`: a snapshot written by the daemon so `onair status` can show
//! what is happening without asking Discord or guessing.

use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::activity::Activity;

pub const STATE_FILE: &str = "state.json";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurrentPresence {
    pub preset: String,
    pub name: String,
    pub activity: Activity,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonState {
    pub pid: u32,
    pub version: String,
    pub started_at_ms: u64,
    pub updated_at_ms: u64,
    pub dry_run: bool,
    pub interval_ms: u64,
    pub discord_connected: bool,
    pub current: Option<CurrentPresence>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

fn state_path(home: &Path) -> PathBuf {
    home.join(STATE_FILE)
}

/// Missing state is `Ok(None)`; an unreadable or malformed file is an error.
pub fn read(home: &Path) -> Result<Option<DaemonState>, String> {
    let path = state_path(home);
    let text = match fs::read_to_string(&path) {
        Ok(text) => text,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(format!("state.json: cannot read file: {err}")),
    };
    serde_json::from_str(&text)
        .map(Some)
        .map_err(|err| format!("state.json: {err}"))
}

/// Writes the state atomically (temporary file, then rename).
pub fn write(home: &Path, state: &DaemonState) -> std::io::Result<()> {
    let text = serde_json::to_string_pretty(state).map_err(std::io::Error::other)?;
    let temp = home.join("state.json.tmp");
    fs::write(&temp, &text)?;
    let target = state_path(home);
    if fs::rename(&temp, &target).is_err() {
        // Some filesystems do not replace on rename; fall back to a direct write.
        fs::write(&target, text)?;
        let _ = fs::remove_file(&temp);
    }
    Ok(())
}

pub fn remove(home: &Path) {
    let _ = fs::remove_file(state_path(home));
    let _ = fs::remove_file(home.join("state.json.tmp"));
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::activity::Timestamps;

    fn sample() -> DaemonState {
        DaemonState {
            pid: 4242,
            version: "0.1.0".into(),
            started_at_ms: 1000,
            updated_at_ms: 2000,
            dry_run: false,
            interval_ms: 2000,
            discord_connected: true,
            current: Some(CurrentPresence {
                preset: "youtube".into(),
                name: "YouTube".into(),
                activity: Activity {
                    details: Some("Watching something".into()),
                    state: Some("on YouTube".into()),
                    timestamps: Some(Timestamps {
                        start: Some(1000),
                        end: None,
                    }),
                    assets: None,
                    buttons: Vec::new(),
                },
            }),
            note: None,
        }
    }

    #[test]
    fn write_read_remove_roundtrip() {
        let home = std::env::temp_dir().join(format!("onair-state-{}", std::process::id()));
        let _ = fs::remove_dir_all(&home);
        fs::create_dir_all(&home).unwrap();
        assert_eq!(read(&home).unwrap(), None);

        let state = sample();
        write(&home, &state).unwrap();
        assert_eq!(read(&home).unwrap(), Some(state));
        assert!(!home.join("state.json.tmp").exists());

        // Overwriting an existing state file works too.
        let mut second = sample();
        second.current = None;
        second.note = Some("waiting for Discord".into());
        write(&home, &second).unwrap();
        assert_eq!(read(&home).unwrap(), Some(second));

        fs::write(home.join(STATE_FILE), "not json").unwrap();
        assert!(read(&home).unwrap_err().contains("state.json"));

        remove(&home);
        assert_eq!(read(&home).unwrap(), None);
        let _ = fs::remove_dir_all(&home);
    }
}
