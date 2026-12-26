//! onair: put what you are watching, listening to and playing on your Discord
//! profile.
//!
//! The crate is split so the interesting parts can be used and tested without
//! Discord or a desktop session:
//!
//! * [`presets`]: TOML presets that match a process and window title and
//!   render an activity.
//! * [`engine`]: the decision loop (priority, ties, pause, idle).
//! * [`discord`]: the local Discord IPC client and delivery bookkeeping.
//! * [`window`]: the real foreground window, idle time and process list on
//!   Windows.
//! * [`config`], [`paths`], [`state`]: files on disk.

pub mod activity;
pub mod config;
pub mod discord;
pub mod engine;
pub mod paths;
pub mod presets;
pub mod state;
pub mod template;
pub mod window;
