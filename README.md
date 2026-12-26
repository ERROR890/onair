<p align="center">
  <img src="assets/logo.svg" alt="onair logo" width="112" height="112">
</p>

<h1 align="center">onair</h1>

<p align="center">Put what you are watching, listening to and playing on your Discord profile.</p>

onair is a small background app for Windows. It looks at the window in front of you, matches the process and window title against a list of presets, and updates your Discord Rich Presence through Discord's local IPC pipe. There is no main window, no browser extension and no account to sign in to. Presets are plain TOML files you can edit or add.

onair is an original implementation released under GPL-3.0-only.

## Features

- **Automatic Rich Presence.** Updates when you switch windows or change what is playing, and clears your status when nothing matches.
- **Tuned for media and games.** Built-in presets for YouTube, YouTube Music, Twitch, Netflix, Spotify, VLC, mpv, Minecraft, Visual Studio Code and Roblox Studio.
- **Works with the browsers people already use.** Chrome, Chromium, Edge, Firefox, Brave, Opera, Vivaldi, Arc, Zen and LibreWolf window titles are recognized for the web presets.
- **Your own presets.** Drop a TOML file into your presences folder to override a built-in preset or add a new app. No recompiling.
- **Sensible rules.** Highest priority wins, ties keep the preset that is already on screen, and `timestamp = "since_start"` keeps its start time while you switch videos in the same app.
- **Steps out of the way.** Clear your status while you are idle, or pause entirely while chosen apps such as OBS or Zoom are running.
- **Offline and private.** No telemetry, no auto-update, no network calls. The only connection onair makes is to Discord's local IPC endpoint.
- **Easy to try before you run it.** `onair test` simulates a window title and shows the activity that would be sent. It works on any platform.
- **Small and scriptable.** Single binary, JSON output on the inspection commands, and a `state.json` snapshot that `onair status` reads.

## Requirements

- Windows 10 or 11 (x64) for live window monitoring.
- Discord desktop app, running and logged in. The web version of Discord does not host the local IPC pipe.
- Rust 1.85 or newer, if you build from source. `onair test` and the test suite also build on Linux and macOS.

## Install

Download the latest release zip from the [releases page](https://github.com/ERROR890/onair/releases), verify it against `SHA256SUMS.txt`, and put `onair.exe` somewhere on your `PATH`, for example `%LOCALAPPDATA%\Programs\onair\`.

Or build from source:

```powershell
git clone https://github.com/ERROR890/onair.git
cd onair
cargo build --release --locked
# target\release\onair.exe
```

## Quick start

1. Create a Discord application so your presence has a name and an application ID.
   - Open <https://discord.com/developers/applications> and click **New Application**.
   - Name it whatever you want people to see in the "Playing ..." line, then open **General Information** and copy the **Application ID**.
   - Optional: under **Rich Presence > Art Assets**, upload the images you want to use with the keys `youtube`, `youtube_music`, `twitch`, `netflix`, `spotify`, `vlc`, `mpv`, `minecraft`, `vscode` and `roblox_studio`. Text still shows if you skip this.
2. Create your config folder:

   ```powershell
   onair init
   ```

   This writes `%APPDATA%\onair\config.toml` and creates `%APPDATA%\onair\presences\`. Run `onair init --presets` if you also want editable copies of the built-in preset files.
3. Put your Application ID in `%APPDATA%\onair\config.toml`:

   ```toml
   client_id = "123456789012345678"
   ```

   Or set the `ONAIR_CLIENT_ID` environment variable instead. It overrides the config value.
4. Check your setup and try it without touching Discord:

   ```powershell
   onair validate
   onair test --process chrome --title "Rust in 100 Seconds - YouTube - Google Chrome"
   ```

   The second command prints the preset and the activity that would be sent.
5. Start the daemon:

   ```powershell
   onair run
   ```

   Leave that terminal open, or start it at sign-in with:

   ```powershell
   onair autostart on
   ```

   Check on it from another terminal with `onair status`.

To preview live matching without sending anything to Discord, use `onair run --dry-run --verbose`.

## Commands

```
onair [--dir <path>] <command> [options]
```

| Command | What it does |
| --- | --- |
| `run` | Watch the foreground window and keep Discord in sync. `--once`, `--dry-run`, `--verbose`, `--interval`, `--ipc-path`, and `--json` with `--once`. |
| `init` | Create the config folder and write `config.toml`. `--presets` copies the built-in presets for editing, `--force` overwrites them. |
| `presets` | List every preset with its priority, kind, enabled state and source. `--json` for scripts. |
| `validate` | Check `config.toml` and the presences folder, reporting every problem at once. `--json` for scripts. |
| `test` | Simulate a window. `--process <name> --title <title>`, plus optional `--idle <seconds>`, `--paused`, `--json`. |
| `status` | Show what the daemon last wrote to `state.json`. `--json` for scripts. |
| `autostart` | `on` or `off`: add or remove the `onair` value in the Windows `HKCU\...\Run` key. |
| `version`, `help` | Print the version or this overview. |

Global option:

- `--dir <path>` uses a different config folder for any command. `ONAIR_HOME` does the same for `run`, `status`, and the commands that read config when the flag is absent. The default is `%APPDATA%\onair` on Windows and `~/.config/onair` elsewhere.

Exit codes: `0` success, `1` runtime failure or invalid config, `2` bad usage.

## Configuration

`%APPDATA%\onair\config.toml` is created by `onair init`. Every key is optional.

```toml
# Discord Application ID. ONAIR_CLIENT_ID overrides this when set.
client_id = "123456789012345678"

# How often the foreground window is checked, in milliseconds.
# 250 to 60000.
interval_ms = 2000

# Clear your status after this many seconds without keyboard or mouse input.
# 0 turns this off.
idle_clear_seconds = 900

# Hide your status while any of these processes is running.
# Process names only, without ".exe".
paused_when_running = ["obs64", "zoom"]

# Preset ids to turn off. "onair presets" lists them.
disabled = ["roblox-studio"]

# Optional: try only this Discord IPC path instead of the usual endpoints.
ipc_path = ""

# Optional priority overrides, 0 to 100. Higher wins.
[priorities]
"youtube-music" = 70
spotify = 55
```

How the daemon behaves:

- **Priority.** When several presets match the same window, the one with the highest priority wins. The default priority comes from the preset's `kind`: game 80, video 60, music 40, other 20. The `[priorities]` table overrides the priority of any preset by id.
- **Ties.** If two matching presets have the same priority, the one currently on screen stays, so your status does not flicker. When nothing is on screen yet, the preset with the alphabetically first id wins.
- **Idle.** After `idle_clear_seconds` with no keyboard or mouse input, the presence is cleared. When you come back it is shown again with a fresh session.
- **Pause.** While any process in `paused_when_running` is running, the presence is cleared. It resumes when those processes exit.
- **No match.** When the foreground window matches no enabled preset, or there is no foreground window, the presence is cleared.
- **Timestamps.** `timestamp = "since_start"` sends the time the current preset started being shown. Changing videos within the same preset keeps that start time. Switching to another preset, pausing, or going idle starts a new session.
- **Discord restarts.** If Discord closes, onair retries with a growing delay up to 30 seconds. While connected it re-sends the current activity every 30 seconds so a restarted Discord gets your status again.
- **Shutdown.** On Ctrl+C the activity is cleared and `state.json` is removed.

## Presets

Built-in presets live inside the binary. Copy any of them into your presences folder with `onair init --presets` to edit them.

| ID | Kind | Default priority | Matches |
| --- | --- | --- | --- |
| `minecraft` | game | 80 | Minecraft: Java Edition world or server |
| `roblox-studio` | game | 80 | Place open in Roblox Studio |
| `youtube` | video | 60 | Video or page title in a supported browser on YouTube |
| `twitch` | video | 60 | Channel open on Twitch |
| `netflix` | video | 60 | Title open on Netflix |
| `vlc` | video | 60 | Media file playing in VLC |
| `mpv` | video | 60 | Media file playing in mpv |
| `youtube-music` | music | 40 | Track playing on YouTube Music in a supported browser |
| `spotify` | music | 40 | Track and artist in the Spotify desktop app window title |
| `vscode` | other | 20 | File and workspace open in VS Code or Cursor |

Files in `%APPDATA%\onair\presences\<id>.toml` replace the built-in preset with that id, or add a new preset when the id is new. Run `onair init --presets` to get editable copies of every built-in. Presets can also be turned off with `disabled` in `config.toml` or with `enabled = false` in the file.

A minimal custom preset:

```toml
name = "Notepad"
description = "The file open in Notepad."
kind = "other"
priority = 30

[match]
process = "notepad"
title = '^(?P<file>.+) - Notepad$'

[activity]
details = "Writing {file|cut:80}"
state = "in Notepad"
large_image = "notes"
large_text = "Notepad"
timestamp = "since_start"
```

See [docs/PRESETS.md](docs/PRESETS.md) for the full reference: matching rules, template filters, limits, buttons, and tips for writing your own presets.

## How it works

```text
foreground window ──► process name + title ──► preset matching ──► Discord IPC
   (every tick)          (Windows APIs)        (regex + templates)    (local pipe)
```

1. Every `interval_ms`, onair asks Windows for the foreground window, its process name and its title, plus the idle time and the process list.
2. Each enabled preset checks the normalized process name with a case-insensitive regex and the title with a regex. Captures become template fields.
3. The engine picks the highest-priority match, applies the idle and pause rules, and renders the activity.
4. If the activity changed (or 30 seconds passed), the Discord sink writes `SET_ACTIVITY` to `discord-ipc-N` on the local machine. The sink keeps a small state machine with backoff, so a closed or restarted Discord is picked up without restarting onair.
5. Each tick writes `state.json` in the config folder, which `onair status` reads.

## Privacy

- onair makes no network connections. It does not include an HTTP client and sends no usage data, crash reports or update checks.
- The only communication is to Discord's local IPC endpoint on the same machine. Discord then decides what to show on your profile.
- Config and state stay in `%APPDATA%\onair` (`config.toml`, `presences/`, `state.json`). Deleting the folder removes everything.
- Window titles are processed in memory and never written to disk, except that the current preset and rendered activity appear in `state.json` and the terminal log.

## Building and testing

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets -- -D warnings
cargo test
cargo build --release --locked
```

The test suite includes unit tests for template rendering, preset compiling and matching, the engine decision loop, config validation and state files. Integration tests start a mock Discord server on a temporary named pipe to check the real IPC client and the delivery sink end to end, and drive the built `onair` binary against temporary config folders.

## Limitations

- Live window monitoring is Windows only. `onair test`, `validate`, `presets` and the unit and integration tests work on Linux and macOS too.
- Browser presets read the window title, not the page URL. If a browser appends a profile name or unusual suffix, tweak the preset's `title` regex.
- Players that do not put the track or channel in their window title need a preset written for their title format, or a companion that does. onair compares process and title only.
- Discord rate limits very frequent activity updates. onair only writes when the rendered activity changes, at most once per tick, so `interval_ms` below a few hundred milliseconds gains little.

## License

[GPL-3.0-only](LICENSE).
