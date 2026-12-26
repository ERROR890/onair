//! Discord local IPC: framing, handshake and SET_ACTIVITY.
//!
//! Discord listens on a local named pipe (`\\.\pipe\discord-ipc-N` on Windows,
//! a Unix socket elsewhere). Every message is a 4-byte opcode, a 4-byte
//! little-endian body length, and a JSON body.
//!
//! [`DiscordSink`] sits on top: it remembers what Discord was last told, only
//! writes when that changes, re-sends periodically to notice a restarted
//! Discord, and backs off when Discord is not running.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process;

use serde_json::{Value, json};

use crate::activity::Activity;

pub const OP_HANDSHAKE: u32 = 0;
pub const OP_FRAME: u32 = 1;
pub const OP_CLOSE: u32 = 2;
pub const OP_PING: u32 = 3;
pub const OP_PONG: u32 = 4;
/// Largest frame body accepted from Discord, as a guard against garbage.
pub const MAX_FRAME_BYTES: usize = 1 << 20;
const MAX_HANDSHAKE_FRAMES: usize = 64;
const MAX_RESPONSE_FRAMES: usize = 256;

/// Re-send the current activity this often to notice a Discord restart.
pub const RESEND_MS: u64 = 30_000;
/// Wait this long before the first reconnect attempt after a failure.
pub const RETRY_INITIAL_MS: u64 = 5_000;
/// Reconnect attempts never back off further than this.
pub const RETRY_MAX_MS: u64 = 30_000;

pub trait ReadWrite: Read + Write {}
impl<T: Read + Write + ?Sized> ReadWrite for T {}

#[derive(Debug)]
pub enum DiscordError {
    Io(io::Error),
    /// No Discord IPC endpoint could be opened.
    NoIpc(String),
    Protocol(String),
    /// Discord answered with an ERROR frame.
    Discord {
        code: i64,
        message: String,
    },
}

impl fmt::Display for DiscordError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DiscordError::Io(err) => write!(f, "Discord IPC I/O error: {err}"),
            DiscordError::NoIpc(message) => f.write_str(message),
            DiscordError::Protocol(message) => write!(f, "Discord IPC protocol error: {message}"),
            DiscordError::Discord { code, message } => {
                write!(f, "Discord rejected the activity: {message} (code {code})")
            }
        }
    }
}

impl std::error::Error for DiscordError {}

impl From<io::Error> for DiscordError {
    fn from(err: io::Error) -> Self {
        DiscordError::Io(err)
    }
}

/// The paths to try, in order. An explicit path (config or `--ipc-path`) is
/// tried alone; otherwise the ten standard Discord IPC endpoints are used.
pub fn candidate_paths(ipc_path: Option<&Path>) -> Vec<PathBuf> {
    if let Some(path) = ipc_path {
        return vec![path.to_path_buf()];
    }
    let mut paths = Vec::new();
    #[cfg(windows)]
    {
        for index in 0..10 {
            paths.push(PathBuf::from(format!(r"\\.\pipe\discord-ipc-{index}")));
        }
    }
    #[cfg(unix)]
    {
        use std::collections::HashSet;
        use std::env;
        let mut roots = Vec::new();
        if let Some(runtime) = env::var_os("XDG_RUNTIME_DIR") {
            let runtime = PathBuf::from(runtime);
            roots.push(runtime.clone());
            roots.push(runtime.join("app/com.discordapp.Discord"));
            roots.push(runtime.join("snap.discord"));
        }
        if let Some(tmp) = env::var_os("TMPDIR") {
            roots.push(PathBuf::from(tmp));
        }
        roots.push(PathBuf::from("/tmp"));
        let mut seen = HashSet::new();
        for root in roots {
            for index in 0..10 {
                let path = root.join(format!("discord-ipc-{index}"));
                if seen.insert(path.clone()) {
                    paths.push(path);
                }
            }
        }
    }
    paths
}

#[cfg(windows)]
fn open_stream(path: &Path) -> io::Result<Box<dyn ReadWrite>> {
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)?;
    Ok(Box::new(file))
}

#[cfg(unix)]
fn open_stream(path: &Path) -> io::Result<Box<dyn ReadWrite>> {
    use std::os::unix::net::UnixStream;
    let stream = UnixStream::connect(path)?;
    Ok(Box::new(stream))
}

fn error_from_frame(payload: &Value) -> DiscordError {
    let data = payload.get("data");
    let code = data
        .and_then(|d| d.get("code"))
        .and_then(Value::as_i64)
        .unwrap_or(0);
    let message = data
        .and_then(|d| d.get("message"))
        .and_then(Value::as_str)
        .unwrap_or("unknown Discord error")
        .to_string();
    DiscordError::Discord { code, message }
}

fn close_reason(payload: &Value) -> String {
    payload
        .get("message")
        .and_then(Value::as_str)
        .or_else(|| {
            payload
                .get("data")
                .and_then(|data| data.get("message"))
                .and_then(Value::as_str)
        })
        .map(|message| format!(": {message}"))
        .unwrap_or_default()
}

/// One connected Discord IPC session.
pub struct DiscordClient {
    stream: Box<dyn ReadWrite>,
    nonce: u64,
    path: PathBuf,
}

impl DiscordClient {
    /// Opens the first working endpoint, says hello and waits for `READY`.
    pub fn connect(
        client_id: &str,
        ipc_path: Option<&Path>,
    ) -> Result<DiscordClient, DiscordError> {
        let explicit = ipc_path.is_some();
        let candidates = candidate_paths(ipc_path);
        let mut last_error: Option<(PathBuf, io::Error)> = None;
        for path in candidates {
            match open_stream(&path) {
                Ok(stream) => {
                    let mut client = DiscordClient {
                        stream,
                        nonce: 0,
                        path,
                    };
                    client.handshake(client_id)?;
                    return Ok(client);
                }
                Err(err) => last_error = Some((path, err)),
            }
        }
        let (path, err) = last_error.expect("candidate_paths is never empty");
        if explicit {
            Err(DiscordError::NoIpc(format!(
                "cannot open the Discord IPC path {}: {err}",
                path.display()
            )))
        } else {
            Err(DiscordError::NoIpc(format!(
                "Discord IPC not found ({err}); is the Discord desktop app running?"
            )))
        }
    }

    /// The endpoint this client connected to.
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn handshake(&mut self, client_id: &str) -> Result<(), DiscordError> {
        self.write_frame(OP_HANDSHAKE, &json!({ "v": 1, "client_id": client_id }))?;
        for _ in 0..MAX_HANDSHAKE_FRAMES {
            let (op, payload) = self.read_frame()?;
            match op {
                OP_PING => self.write_frame(OP_PONG, &payload)?,
                OP_FRAME => match payload.get("evt").and_then(Value::as_str) {
                    Some("READY") => return Ok(()),
                    Some("ERROR") => return Err(error_from_frame(&payload)),
                    _ => {}
                },
                OP_CLOSE => {
                    return Err(DiscordError::Protocol(format!(
                        "Discord closed the connection during the handshake{}",
                        close_reason(&payload)
                    )));
                }
                other => {
                    return Err(DiscordError::Protocol(format!(
                        "unexpected opcode {other} during the handshake"
                    )));
                }
            }
        }
        Err(DiscordError::Protocol(
            "Discord never sent READY after the handshake".into(),
        ))
    }

    fn next_nonce(&mut self) -> String {
        self.nonce += 1;
        format!("onair-{}", self.nonce)
    }

    /// Sets the activity, or clears it when `activity` is `None`, and waits
    /// for Discord's answer to this request. Returns an error when Discord
    /// rejects it.
    pub fn set_activity(&mut self, activity: Option<&Activity>) -> Result<(), DiscordError> {
        let nonce = self.next_nonce();
        let activity_value = match activity {
            Some(activity) => serde_json::to_value(activity)
                .map_err(|err| DiscordError::Protocol(format!("cannot encode activity: {err}")))?,
            None => Value::Null,
        };
        self.write_frame(
            OP_FRAME,
            &json!({
                "cmd": "SET_ACTIVITY",
                "args": { "pid": process::id(), "activity": activity_value },
                "nonce": nonce,
            }),
        )?;

        for _ in 0..MAX_RESPONSE_FRAMES {
            let (op, payload) = self.read_frame()?;
            match op {
                OP_PING => self.write_frame(OP_PONG, &payload)?,
                OP_FRAME => {
                    let matches =
                        payload.get("nonce").and_then(Value::as_str) == Some(nonce.as_str());
                    if !matches {
                        continue;
                    }
                    if payload.get("evt").and_then(Value::as_str) == Some("ERROR") {
                        return Err(error_from_frame(&payload));
                    }
                    return Ok(());
                }
                OP_CLOSE => {
                    return Err(DiscordError::Protocol(format!(
                        "Discord closed the connection{}",
                        close_reason(&payload)
                    )));
                }
                other => {
                    return Err(DiscordError::Protocol(format!(
                        "unexpected opcode {other} while waiting for a reply"
                    )));
                }
            }
        }
        Err(DiscordError::Protocol(
            "Discord never answered SET_ACTIVITY".into(),
        ))
    }

    fn write_frame(&mut self, op: u32, payload: &Value) -> Result<(), DiscordError> {
        let body = serde_json::to_vec(payload)
            .map_err(|err| DiscordError::Protocol(format!("cannot encode frame: {err}")))?;
        if body.len() > MAX_FRAME_BYTES {
            return Err(DiscordError::Protocol(format!(
                "frame of {} bytes is too large to send",
                body.len()
            )));
        }
        let mut frame = Vec::with_capacity(8 + body.len());
        frame.extend_from_slice(&op.to_le_bytes());
        frame.extend_from_slice(&(body.len() as u32).to_le_bytes());
        frame.extend_from_slice(&body);
        self.stream.write_all(&frame)?;
        self.stream.flush()?;
        Ok(())
    }

    fn read_frame(&mut self) -> Result<(u32, Value), DiscordError> {
        let mut head = [0u8; 8];
        match self.stream.read_exact(&mut head) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(DiscordError::Protocol(
                    "Discord closed the connection".into(),
                ));
            }
            Err(err) => return Err(DiscordError::Io(err)),
        }
        let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
        let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
        if len > MAX_FRAME_BYTES {
            return Err(DiscordError::Protocol(format!(
                "frame of {len} bytes is too large"
            )));
        }
        let mut body = vec![0u8; len];
        match self.stream.read_exact(&mut body) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(DiscordError::Protocol(
                    "Discord closed the connection mid-frame".into(),
                ));
            }
            Err(err) => return Err(DiscordError::Io(err)),
        }
        let payload: Value = serde_json::from_slice(&body)
            .map_err(|err| DiscordError::Protocol(format!("invalid JSON frame: {err}")))?;
        Ok((op, payload))
    }
}

/// What [`DiscordSink::apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Delivery {
    /// Discord already has the wanted state.
    Unchanged,
    /// An activity was sent.
    Sent,
    /// The activity was cleared.
    Cleared,
    /// The same activity was re-sent to keep the connection honest.
    Refreshed,
    /// Discord could not be reached; the reason is included.
    Waiting(String),
}

/// Keeps Discord in sync with the activity the engine wants to show.
pub struct DiscordSink {
    client_id: String,
    ipc_path: Option<PathBuf>,
    client: Option<DiscordClient>,
    sent: Option<Activity>,
    last_write_ms: u64,
    retry_at_ms: u64,
    retry_delay_ms: u64,
    last_error: Option<String>,
}

impl DiscordSink {
    pub fn new(client_id: impl Into<String>, ipc_path: Option<PathBuf>) -> DiscordSink {
        DiscordSink {
            client_id: client_id.into(),
            ipc_path,
            client: None,
            sent: None,
            last_write_ms: 0,
            retry_at_ms: 0,
            retry_delay_ms: RETRY_INITIAL_MS,
            last_error: None,
        }
    }

    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Makes Discord match `desired` (`None` means no activity). Safe to call
    /// on every tick. Failed attempts are retried with a growing delay, and
    /// the current activity is re-sent every [`RESEND_MS`] to notice a
    /// restarted Discord.
    pub fn apply(&mut self, desired: Option<&Activity>, now_ms: u64) -> Delivery {
        let needs_clear = self.sent.is_some() && desired.is_none();
        let needs_show = match (&self.sent, desired) {
            (None, Some(_)) => true,
            (Some(sent), Some(want)) => sent != want,
            _ => false,
        };
        let heartbeat_due = desired.is_some()
            && self.sent.is_some()
            && now_ms.saturating_sub(self.last_write_ms) >= RESEND_MS;
        if !needs_clear && !needs_show && !heartbeat_due {
            return Delivery::Unchanged;
        }
        if now_ms < self.retry_at_ms {
            return Delivery::Waiting(
                self.last_error
                    .clone()
                    .unwrap_or_else(|| "Discord is not reachable".into()),
            );
        }

        match self.write(desired) {
            Ok(()) => {
                self.sent = desired.cloned();
                self.last_write_ms = now_ms;
                self.retry_at_ms = 0;
                self.retry_delay_ms = RETRY_INITIAL_MS;
                self.last_error = None;
                if needs_clear {
                    Delivery::Cleared
                } else if needs_show {
                    Delivery::Sent
                } else {
                    Delivery::Refreshed
                }
            }
            Err(err) => {
                self.client = None;
                self.sent = None;
                self.retry_at_ms = now_ms.saturating_add(self.retry_delay_ms);
                self.retry_delay_ms = (self.retry_delay_ms * 2).min(RETRY_MAX_MS);
                let message = err.to_string();
                self.last_error = Some(message.clone());
                Delivery::Waiting(message)
            }
        }
    }

    fn write(&mut self, desired: Option<&Activity>) -> Result<(), DiscordError> {
        if self.client.is_none() {
            self.client = Some(DiscordClient::connect(
                &self.client_id,
                self.ipc_path.as_deref(),
            )?);
        }
        match self.client.as_mut() {
            Some(client) => client.set_activity(desired),
            None => unreachable!("client was just connected"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn explicit_ipc_path_is_the_only_candidate() {
        let path = Path::new(r"\\.\pipe\my-discord");
        assert_eq!(candidate_paths(Some(path)), vec![path.to_path_buf()]);
    }

    #[cfg(windows)]
    #[test]
    fn default_windows_candidates_are_the_ten_discord_pipes() {
        let paths = candidate_paths(None);
        assert_eq!(paths.len(), 10);
        assert_eq!(paths[0], PathBuf::from(r"\\.\pipe\discord-ipc-0"));
        assert_eq!(paths[9], PathBuf::from(r"\\.\pipe\discord-ipc-9"));
    }

    #[cfg(unix)]
    #[test]
    fn default_unix_candidates_include_tmp() {
        let paths = candidate_paths(None);
        assert!(paths.contains(&PathBuf::from("/tmp/discord-ipc-0")));
        assert!(paths.len() >= 10);
    }

    #[test]
    fn error_messages_name_the_problem() {
        let rejected = error_from_frame(&json!({
            "evt": "ERROR",
            "data": { "code": 4000, "message": "child \"details\" is too long" }
        }));
        assert!(matches!(rejected, DiscordError::Discord { code: 4000, .. }));
        assert_eq!(
            rejected.to_string(),
            "Discord rejected the activity: child \"details\" is too long (code 4000)"
        );
        let io = DiscordError::Io(io::Error::new(io::ErrorKind::BrokenPipe, "pipe broke"));
        assert!(io.to_string().contains("pipe broke"));
        let protocol = DiscordError::Protocol("bad frame".into());
        assert!(protocol.to_string().contains("bad frame"));
        assert_eq!(
            error_from_frame(&json!({})).to_string(),
            "Discord rejected the activity: unknown Discord error (code 0)"
        );
    }

    #[test]
    fn missing_endpoint_is_reported_as_no_ipc() {
        #[cfg(windows)]
        let path = PathBuf::from(format!(r"\\.\pipe\onair-missing-{}", process::id()));
        #[cfg(unix)]
        let path = PathBuf::from(format!("/tmp/onair-missing-{}", process::id()));
        let err = match DiscordClient::connect("123456789012345678", Some(&path)) {
            Ok(_) => panic!("there should be no mock Discord at {path:?}"),
            Err(err) => err,
        };
        assert!(matches!(err, DiscordError::NoIpc(_)));
        assert!(err.to_string().contains("cannot open the Discord IPC path"));
    }

    #[test]
    fn sink_reports_waiting_without_discord() {
        #[cfg(windows)]
        let path = PathBuf::from(format!(r"\\.\pipe\onair-missing-sink-{}", process::id()));
        #[cfg(unix)]
        let path = PathBuf::from(format!("/tmp/onair-missing-sink-{}", process::id()));
        let mut sink = DiscordSink::new("123456789012345678", Some(path));
        let activity = Activity {
            details: Some("Testing".into()),
            ..Activity::default()
        };
        let first = sink.apply(Some(&activity), 1_000);
        assert!(
            matches!(first, Delivery::Waiting(ref message) if message.contains("cannot open")),
            "{first:?}"
        );
        assert!(!sink.is_connected());
        assert!(sink.last_error().is_some());
        // Backoff: the next attempt is not made before retry_at.
        let second = sink.apply(Some(&activity), 1_001);
        assert!(matches!(second, Delivery::Waiting(_)));
        // Nothing wanted and nothing sent: no connection attempt, no work.
        assert_eq!(sink.apply(None, 1_002), Delivery::Unchanged);
    }
}
