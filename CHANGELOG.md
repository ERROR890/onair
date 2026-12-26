# Changelog

All notable changes to onair are listed here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project uses [Semantic Versioning](https://semver.org/).

## [0.1.0-beta] - 2026-12-26

First beta release. Live monitoring requires Windows 10 or 11; `onair test` and the test suite work on other platforms.

### Added

- Background daemon (`onair run`) that reads the foreground window's process and title and keeps Discord Rich Presence in sync over the local IPC pipe.
- Ten built-in presets: YouTube, YouTube Music, Twitch, Netflix, Spotify, VLC, mpv, Minecraft, Visual Studio Code and Roblox Studio.
- TOML presets in `<config folder>/presences/` that override built-in presets or add new apps, with regex matching on process and title, named captures, templates with `upper`, `lower`, `trim` and `cut:N` filters, image assets, tooltips, `since_start` timestamps and up to two buttons.
- Priority selection (`kind` defaults plus `[priorities]` overrides), with ties keeping the preset already on screen.
- Idle clearing after `idle_clear_seconds` and pausing while chosen processes are running.
- Discord IPC client with handshake, `SET_ACTIVITY`, error reporting, periodic re-send, exponential reconnect backoff, and shutdown clearing.
- Commands: `run` (`--once`, `--dry-run`, `--verbose`, `--interval`, `--ipc-path`, `--json`), `init` (`--presets`, `--force`), `presets`, `validate`, `test`, `status` and `autostart`.
- JSON output for `presets`, `validate`, `test`, `status` and `run --once`.
- `state.json` snapshot written by the daemon and read by `onair status`.
- Unit tests, mock-Discord IPC integration tests and CLI integration tests.
- README, preset reference, logo and GitHub Actions workflows for CI and tagged releases.

[0.1.0-beta]: https://github.com/ERROR890/onair/releases/tag/v0.1.0-beta
