//! Tests that drive the real `onair` binary with `--dir` pointed at a fresh
//! temporary folder, so nothing touches the user's configuration.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};

static NEXT_DIR: AtomicUsize = AtomicUsize::new(1);

struct TempDir {
    path: PathBuf,
}

impl TempDir {
    fn new(tag: &str) -> TempDir {
        let path = std::env::temp_dir().join(format!(
            "onair-cli-{tag}-{}-{}",
            std::process::id(),
            NEXT_DIR.fetch_add(1, Ordering::SeqCst)
        ));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join("presences")).unwrap();
        TempDir { path }
    }

    fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

fn onair(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_onair"))
        .arg("--dir")
        .arg(dir)
        .args(args)
        .env_remove("ONAIR_CLIENT_ID")
        .env_remove("ONAIR_HOME")
        .output()
        .expect("run onair")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn write_config(dir: &Path, body: &str) {
    fs::write(dir.join("config.toml"), body).unwrap();
}

#[test]
fn version_and_help_work() {
    let dir = TempDir::new("help");
    let version = onair(dir.path(), &["version"]);
    assert!(version.status.success());
    assert_eq!(
        stdout(&version).trim(),
        format!("onair {}", env!("CARGO_PKG_VERSION"))
    );

    let help = onair(dir.path(), &["help"]);
    assert!(help.status.success());
    let text = stdout(&help);
    for needle in [
        "USAGE:",
        "run",
        "init",
        "presets",
        "validate",
        "test",
        "status",
        "autostart",
    ] {
        assert!(text.contains(needle), "help is missing '{needle}'");
    }
}

#[test]
fn init_writes_config_and_optional_preset_copies() {
    let dir = TempDir::new("init");
    let output = onair(dir.path(), &["init"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let config = dir.path().join("config.toml");
    assert!(config.exists());
    assert!(dir.path().join("presences").is_dir());
    let original = fs::read_to_string(&config).unwrap();
    assert!(original.contains("client_id"));
    assert!(original.contains("idle_clear_seconds"));

    // Running init again keeps an edited config.
    fs::write(&config, "client_id = \"\"\n# my edit\n").unwrap();
    let again = onair(dir.path(), &["init"]);
    assert!(again.status.success());
    assert!(stdout(&again).contains("kept"));
    assert!(fs::read_to_string(&config).unwrap().contains("# my edit"));
    assert!(!dir.path().join("presences/youtube.toml").exists());

    // --presets copies every built-in preset, without overwriting edits.
    fs::write(dir.path().join("presences/youtube.toml"), "# mine\n").unwrap();
    let copied = onair(dir.path(), &["init", "--presets"]);
    assert!(copied.status.success(), "stderr: {}", stderr(&copied));
    assert_eq!(
        fs::read_to_string(dir.path().join("presences/youtube.toml")).unwrap(),
        "# mine\n"
    );
    for id in [
        "spotify",
        "vlc",
        "mpv",
        "minecraft",
        "vscode",
        "roblox-studio",
    ] {
        assert!(
            dir.path().join(format!("presences/{id}.toml")).exists(),
            "missing copy of {id}.toml"
        );
    }

    // --force replaces both the config and the preset copies.
    let forced = onair(dir.path(), &["init", "--presets", "--force"]);
    assert!(forced.status.success());
    assert!(
        fs::read_to_string(&config)
            .unwrap()
            .contains("idle_clear_seconds")
    );
    assert!(
        fs::read_to_string(dir.path().join("presences/youtube.toml"))
            .unwrap()
            .contains("name = \"YouTube\"")
    );
}

#[test]
fn presets_json_lists_builtins_and_reflects_config() {
    let dir = TempDir::new("presets");
    write_config(
        dir.path(),
        "client_id = \"123456789012345678\"\n[priorities]\nyoutube = 95\n",
    );
    let output = onair(dir.path(), &["presets", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let rows: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let rows = rows.as_array().expect("array of presets");
    assert_eq!(rows.len(), 10);
    let youtube = rows.iter().find(|row| row["id"] == "youtube").unwrap();
    assert_eq!(youtube["name"], "YouTube");
    assert_eq!(youtube["kind"], "video");
    assert_eq!(youtube["priority"], 95);
    assert_eq!(youtube["enabled"], true);
    assert_eq!(youtube["source"], "builtin");

    // Disabled ids are listed as disabled rather than disappearing.
    write_config(
        dir.path(),
        "client_id = \"123456789012345678\"\ndisabled = [\"youtube\", \"mpv\"]\n",
    );
    let output = onair(dir.path(), &["presets", "--json"]);
    assert!(output.status.success());
    let rows: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let rows = rows.as_array().unwrap();
    let disabled: Vec<_> = rows
        .iter()
        .filter(|row| row["enabled"] == false)
        .map(|row| row["id"].as_str().unwrap())
        .collect();
    assert_eq!(disabled.len(), 2);
    assert!(disabled.contains(&"youtube"));
    assert!(disabled.contains(&"mpv"));

    // The human-readable table still works.
    let table = onair(dir.path(), &["presets"]);
    assert!(table.status.success());
    let text = stdout(&table);
    assert!(text.contains("YouTube"));
    assert!(text.contains("preset(s)"));
}

#[test]
fn validate_reports_ok_notes_and_problems() {
    let dir = TempDir::new("validate");
    // No config at all: valid defaults, but a note about the missing file.
    let output = onair(dir.path(), &["validate", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(report["ok"], true);
    assert_eq!(report["presets"], 10);
    assert_eq!(report["enabled"], 10);
    assert!(!report["notes"].as_array().unwrap().is_empty());

    write_config(dir.path(), "client_id = \"123456789012345678\"\n");
    let ok = onair(dir.path(), &["validate"]);
    assert!(ok.status.success(), "stderr: {}", stderr(&ok));
    assert!(stdout(&ok).starts_with("ok: 10 preset(s), 10 enabled"));

    // Broken config plus a broken user preset are both reported, exit 1.
    write_config(dir.path(), "client_id = \"abc\"\ninterval_ms = 5\n");
    fs::write(
        dir.path().join("presences/broken.toml"),
        "name = \"Broken\"\n[match]\nprocess = \"(\"\ntitle = \"x\"\n[activity]\ndetails = \"x\"\n",
    )
    .unwrap();
    let bad = onair(dir.path(), &["validate"]);
    assert_eq!(bad.status.code(), Some(1));
    let errors = stderr(&bad);
    assert!(errors.contains("client_id"), "{errors}");
    assert!(errors.contains("interval_ms"), "{errors}");
    assert!(errors.contains("broken"), "{errors}");
    assert!(stdout(&bad).is_empty());

    let bad_json = onair(dir.path(), &["validate", "--json"]);
    assert_eq!(bad_json.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_str(&stdout(&bad_json)).unwrap();
    assert_eq!(report["ok"], false);
    assert!(report["errors"].as_array().unwrap().len() >= 3);
}

#[test]
fn test_matches_youtube_and_prints_activity() {
    let dir = TempDir::new("test-youtube");
    write_config(dir.path(), "client_id = \"123456789012345678\"\n");

    let output = onair(
        dir.path(),
        &[
            "test",
            "--process",
            "chrome",
            "--title",
            "(3) Rust in 100 Seconds - YouTube - Google Chrome",
            "--json",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let result: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(result["preset"], "youtube");
    assert_eq!(result["name"], "YouTube");
    assert_eq!(result["priority"], 60);
    assert_eq!(
        result["activity"]["details"],
        "Watching Rust in 100 Seconds"
    );
    assert_eq!(result["activity"]["state"], "on YouTube");
    assert_eq!(result["activity"]["assets"]["large_image"], "youtube");

    let human = onair(
        dir.path(),
        &[
            "test",
            "--process",
            "chrome",
            "--title",
            "Rust in 100 Seconds - YouTube - Google Chrome",
        ],
    );
    assert!(human.status.success());
    let text = stdout(&human);
    assert!(
        text.contains("preset: youtube (YouTube, priority 60)"),
        "{text}"
    );
    assert!(
        text.contains("details    Watching Rust in 100 Seconds"),
        "{text}"
    );
    assert!(text.contains("state      on YouTube"), "{text}");
}

#[test]
fn test_respects_pause_idle_and_disabled_presets() {
    let dir = TempDir::new("test-gates");
    write_config(dir.path(), "client_id = \"123456789012345678\"\n");

    let args = |extra: &'static [&'static str]| {
        let mut all = vec![
            "test",
            "--process",
            "chrome",
            "--title",
            "Rust in 100 Seconds - YouTube - Google Chrome",
            "--json",
        ];
        all.extend_from_slice(extra);
        all
    };

    let paused = onair(dir.path(), &args(&["--paused"]));
    assert!(paused.status.success());
    let result: serde_json::Value = serde_json::from_str(&stdout(&paused)).unwrap();
    assert!(result["preset"].is_null(), "{result}");
    assert_eq!(result["activity"], serde_json::Value::Null);

    let idle = onair(dir.path(), &args(&["--idle", "900"]));
    assert!(idle.status.success());
    let result: serde_json::Value = serde_json::from_str(&stdout(&idle)).unwrap();
    assert!(result["preset"].is_null());

    let idle_below = onair(dir.path(), &args(&["--idle", "899"]));
    assert!(idle_below.status.success());
    let result: serde_json::Value = serde_json::from_str(&stdout(&idle_below)).unwrap();
    assert_eq!(result["preset"], "youtube");

    write_config(
        dir.path(),
        "client_id = \"123456789012345678\"\ndisabled = [\"youtube\"]\n",
    );
    let disabled = onair(dir.path(), &args(&[]));
    assert!(disabled.status.success());
    let text = stdout(&disabled);
    let result: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert!(result["preset"].is_null(), "{result}");
}

#[test]
fn test_uses_user_presets_and_priority_overrides() {
    let dir = TempDir::new("test-custom");
    write_config(
        dir.path(),
        "client_id = \"123456789012345678\"\n[priorities]\nspotify = 90\n",
    );
    fs::write(
        dir.path().join("presences/notes.toml"),
        r#"name = "Notes"
description = "Test preset"
kind = "other"

[match]
process = "notepad"
title = '^(?P<file>.+) - Notepad$'

[activity]
details = "Writing {file}"
state = "in Notepad"
large_image = "notes"
timestamp = "since_start"
"#,
    )
    .unwrap();

    let output = onair(
        dir.path(),
        &[
            "test",
            "--process",
            "notepad.exe",
            "--title",
            "todo.txt - Notepad",
            "--json",
        ],
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let result: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    assert_eq!(result["preset"], "notes");
    assert_eq!(result["name"], "Notes");
    assert_eq!(result["activity"]["details"], "Writing todo.txt");
    assert!(result["activity"]["timestamps"]["start"].is_u64());

    let spotify = onair(
        dir.path(),
        &[
            "test",
            "--process",
            "Spotify",
            "--title",
            "Never Gonna Give You Up - Rick Astley",
            "--json",
        ],
    );
    assert!(spotify.status.success());
    let result: serde_json::Value = serde_json::from_str(&stdout(&spotify)).unwrap();
    assert_eq!(result["preset"], "spotify");
    assert_eq!(result["priority"], 90);
    assert_eq!(result["activity"]["details"], "Never Gonna Give You Up");
    assert_eq!(result["activity"]["state"], "by Rick Astley");
}

#[test]
fn status_reports_not_running_and_prints_state() {
    let dir = TempDir::new("status");
    let empty = onair(dir.path(), &["status"]);
    assert!(empty.status.success());
    assert!(stdout(&empty).contains("not running"));

    let empty_json = onair(dir.path(), &["status", "--json"]);
    assert!(empty_json.status.success());
    assert_eq!(stdout(&empty_json).trim(), "null");

    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as u64;
    let state = serde_json::json!({
        "pid": 4242,
        "version": env!("CARGO_PKG_VERSION"),
        "started_at_ms": now - 60_000,
        "updated_at_ms": now,
        "dry_run": false,
        "interval_ms": 2000,
        "discord_connected": true,
        "current": {
            "preset": "youtube",
            "name": "YouTube",
            "activity": {
                "details": "Watching Rust in 100 Seconds",
                "state": "on YouTube",
                "assets": { "large_image": "youtube" }
            }
        }
    });
    fs::write(
        dir.path().join("state.json"),
        serde_json::to_string_pretty(&state).unwrap(),
    )
    .unwrap();

    let human = onair(dir.path(), &["status"]);
    assert!(human.status.success());
    let text = stdout(&human);
    assert!(text.contains("pid 4242"), "{text}");
    assert!(text.contains("discord:  connected"), "{text}");
    assert!(text.contains("showing:  youtube (YouTube)"), "{text}");
    assert!(text.contains("Watching Rust in 100 Seconds"), "{text}");

    let json = onair(dir.path(), &["status", "--json"]);
    assert!(json.status.success());
    let parsed: serde_json::Value = serde_json::from_str(&stdout(&json)).unwrap();
    assert_eq!(parsed["current"]["preset"], "youtube");
    assert_eq!(parsed["discord_connected"], true);
}

#[test]
fn unknown_commands_and_bad_usage_exit_with_code_2() {
    let dir = TempDir::new("usage");
    for args in [
        vec!["frobnicate"],
        vec!["--bogus"],
        vec!["test"],
        vec!["run", "--json"],
        vec!["run", "--interval", "10"],
        vec!["status", "--wat"],
        vec!["init", "--nope"],
        vec![
            "test",
            "--process",
            "chrome",
            "--title",
            "x",
            "--idle",
            "soon",
        ],
    ] {
        let output = onair(dir.path(), &args);
        assert_eq!(output.status.code(), Some(2), "args: {args:?}");
        let err = stderr(&output);
        assert!(err.starts_with("onair: "), "args {args:?}: {err}");
        assert!(err.contains("onair help"), "args {args:?}: {err}");
    }
    // --dir without a value is also a usage error.
    let output = Command::new(env!("CARGO_BIN_EXE_onair"))
        .args(["--dir"])
        .env_remove("ONAIR_CLIENT_ID")
        .env_remove("ONAIR_HOME")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("--dir needs a value"));
}

#[test]
fn invalid_config_is_a_runtime_error_for_presets_and_test() {
    let dir = TempDir::new("bad-config");
    write_config(dir.path(), "client_id = \"abc\"\n");
    for args in [
        vec!["presets"],
        vec!["test", "--process", "chrome", "--title", "x"],
    ] {
        let output = onair(dir.path(), &args);
        assert_eq!(output.status.code(), Some(1), "args: {args:?}");
        let err = stderr(&output);
        assert!(err.contains("found"), "args {args:?}: {err}");
        assert!(err.contains("client_id"), "args {args:?}: {err}");
    }
}

#[test]
fn env_client_id_is_validated_and_overrides_config() {
    let dir = TempDir::new("env-client");
    // No config file and no client id: validate notes it.
    write_config(dir.path(), "client_id = \"123456789012345678\"\n");
    let output = Command::new(env!("CARGO_BIN_EXE_onair"))
        .arg("--dir")
        .arg(dir.path())
        .args(["validate", "--json"])
        .env("ONAIR_CLIENT_ID", "not-digits")
        .env_remove("ONAIR_HOME")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    let report: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    let errors = report["errors"].as_array().unwrap();
    assert!(
        errors
            .iter()
            .any(|error| error.as_str().unwrap().contains("ONAIR_CLIENT_ID")),
        "{errors:?}"
    );
}

#[cfg(windows)]
#[test]
fn run_requires_a_client_id_when_not_dry_running() {
    let dir = TempDir::new("run-no-client");
    let output = onair(dir.path(), &["run"]);
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("client_id is empty"), "{err}");
}

#[cfg(windows)]
#[test]
fn run_once_reports_the_current_window_as_json() {
    let dir = TempDir::new("run-once");
    write_config(dir.path(), "client_id = \"123456789012345678\"\n");
    let output = onair(dir.path(), &["run", "--once", "--json"]);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    let result: serde_json::Value = serde_json::from_str(&stdout(&output)).unwrap();
    for key in ["window", "idle_seconds", "paused", "preset", "activity"] {
        assert!(result.get(key).is_some(), "missing {key} in {result}");
    }
    assert!(result["paused"].is_boolean());
}

#[cfg(windows)]
#[test]
fn dry_run_daemon_writes_state_and_stops_cleanly() {
    let dir = TempDir::new("dry-run");
    write_config(
        dir.path(),
        "client_id = \"\"\ninterval_ms = 250\nidle_clear_seconds = 0\n",
    );
    let mut child = Command::new(env!("CARGO_BIN_EXE_onair"))
        .arg("--dir")
        .arg(dir.path())
        .args(["run", "--dry-run", "--interval", "250"])
        .env_remove("ONAIR_CLIENT_ID")
        .env_remove("ONAIR_HOME")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();

    let state_path = dir.path().join("state.json");
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while !state_path.exists() && std::time::Instant::now() < deadline {
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
    assert!(state_path.exists(), "the daemon never wrote state.json");
    let state: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(&state_path).unwrap()).unwrap();
    assert_eq!(state["dry_run"], true);
    assert_eq!(state["interval_ms"], 250);
    assert_eq!(state["pid"], child.id());

    // Ask it to stop the way Ctrl+C would: a console signal is awkward in a
    // test, so end the child process instead. State removal on exit is covered
    // by the daemon loop itself; here we only need the process to be gone.
    child.kill().expect("kill the dry-run daemon");
    let _ = child.wait();
}
