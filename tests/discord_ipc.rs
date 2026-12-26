//! End-to-end tests for the Discord IPC client and the delivery sink.
//!
//! Each test starts a tiny mock Discord server: a named pipe on Windows, a
//! Unix socket elsewhere. The client is the real one.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};

use onair::activity::{Activity, Assets, Button, Timestamps};
use onair::discord::{
    Delivery, DiscordClient, DiscordError, DiscordSink, MAX_FRAME_BYTES, OP_FRAME, OP_HANDSHAKE,
    OP_PING, OP_PONG, RESEND_MS,
};
use serde_json::{Value, json};

const CLIENT_ID: &str = "123456789012345678";

trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

static NEXT_SERVER: AtomicUsize = AtomicUsize::new(1);

fn unique_name() -> String {
    format!(
        "onair-test-{}-{}",
        std::process::id(),
        NEXT_SERVER.fetch_add(1, Ordering::SeqCst)
    )
}

struct MockServer {
    path: PathBuf,
    handle: Option<JoinHandle<()>>,
}

impl MockServer {
    fn start<F>(handler: F) -> MockServer
    where
        F: FnOnce(Box<dyn Stream>) + Send + 'static,
    {
        #[cfg(windows)]
        let path = PathBuf::from(format!(r"\\.\pipe\{}", unique_name()));
        #[cfg(unix)]
        let path = std::env::temp_dir().join(unique_name());
        MockServer::start_at(&path, handler)
    }

    fn start_at<F>(path: &Path, handler: F) -> MockServer
    where
        F: FnOnce(Box<dyn Stream>) + Send + 'static,
    {
        #[cfg(windows)]
        {
            use std::os::windows::ffi::OsStrExt;
            use std::os::windows::io::FromRawHandle;
            use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
            use windows_sys::Win32::System::Pipes::{ConnectNamedPipe, CreateNamedPipeW};

            let wide: Vec<u16> = path
                .as_os_str()
                .encode_wide()
                .chain(std::iter::once(0))
                .collect();
            // PIPE_ACCESS_DUPLEX (3), byte type + byte read mode + blocking wait (0),
            // one instance, 64 KiB buffers, default timeout.
            let handle = unsafe {
                CreateNamedPipeW(
                    wide.as_ptr(),
                    0x0000_0003,
                    0,
                    1,
                    65_536,
                    65_536,
                    0,
                    std::ptr::null_mut(),
                )
            };
            assert!(
                !handle.is_null() && handle != INVALID_HANDLE_VALUE,
                "CreateNamedPipeW failed: {}",
                std::io::Error::last_os_error()
            );
            let file = unsafe { std::fs::File::from_raw_handle(handle) };
            let raw = handle as usize;
            let thread = thread::spawn(move || {
                // Returns 0 with ERROR_PIPE_CONNECTED if the client got there first.
                let pipe = raw as windows_sys::Win32::Foundation::HANDLE;
                unsafe { ConnectNamedPipe(pipe, std::ptr::null_mut()) };
                handler(Box::new(file));
            });
            MockServer {
                path: path.to_path_buf(),
                handle: Some(thread),
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::net::UnixListener;

            let _ = std::fs::remove_file(path);
            let listener = UnixListener::bind(path).expect("bind mock Discord socket");
            let thread = thread::spawn(move || match listener.accept() {
                Ok((stream, _)) => handler(Box::new(stream)),
                Err(err) => panic!("mock Discord accept failed: {err}"),
            });
            MockServer {
                path: path.to_path_buf(),
                handle: Some(thread),
            }
        }
    }

    fn path(&self) -> &Path {
        &self.path
    }

    fn join(mut self) {
        if let Some(handle) = self.handle.take() {
            handle.join().expect("mock Discord server thread panicked");
        }
        #[cfg(unix)]
        let _ = std::fs::remove_file(&self.path);
    }
}

fn read_frame<R: Read + ?Sized>(stream: &mut R) -> (u32, Value) {
    let mut head = [0u8; 8];
    stream.read_exact(&mut head).expect("read frame header");
    let op = u32::from_le_bytes([head[0], head[1], head[2], head[3]]);
    let len = u32::from_le_bytes([head[4], head[5], head[6], head[7]]) as usize;
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).expect("read frame body");
    (op, serde_json::from_slice(&body).expect("frame JSON"))
}

fn write_frame<W: Write + ?Sized>(stream: &mut W, op: u32, payload: &Value) {
    let body = serde_json::to_vec(payload).unwrap();
    stream.write_all(&op.to_le_bytes()).unwrap();
    stream
        .write_all(&(body.len() as u32).to_le_bytes())
        .unwrap();
    stream.write_all(&body).unwrap();
    stream.flush().unwrap();
}

fn expect_handshake(stream: &mut dyn Stream) {
    let (op, payload) = read_frame(stream);
    assert_eq!(op, OP_HANDSHAKE);
    assert_eq!(payload, json!({ "v": 1, "client_id": CLIENT_ID }));
    write_frame(
        stream,
        OP_FRAME,
        &json!({
            "cmd": "DISPATCH",
            "evt": "READY",
            "data": { "v": 1, "user": { "id": "1", "username": "mock" } }
        }),
    );
}

fn sample_activity() -> Activity {
    Activity {
        details: Some("Watching Rust in 100 Seconds".into()),
        state: Some("on YouTube".into()),
        timestamps: Some(Timestamps {
            start: Some(1_700_000_000_000),
            end: None,
        }),
        assets: Some(Assets {
            large_image: Some("youtube".into()),
            large_text: Some("YouTube".into()),
            small_image: None,
            small_text: None,
        }),
        buttons: vec![Button {
            label: "Watch".into(),
            url: "https://example.com/watch".into(),
        }],
    }
}

fn success_response(request: &Value) -> Value {
    json!({
        "cmd": "SET_ACTIVITY",
        "data": { "name": "Mock App", "type": 0 },
        "evt": null,
        "nonce": request["nonce"].clone(),
    })
}

#[test]
fn handshake_set_and_clear_roundtrip() {
    let server = MockServer::start(|mut stream| {
        expect_handshake(&mut *stream);

        let (op, request) = read_frame(&mut *stream);
        assert_eq!(op, OP_FRAME);
        assert_eq!(request["cmd"], "SET_ACTIVITY");
        assert_eq!(request["args"]["pid"], u64::from(std::process::id()));
        let activity = &request["args"]["activity"];
        assert_eq!(activity["details"], "Watching Rust in 100 Seconds");
        assert_eq!(activity["state"], "on YouTube");
        assert_eq!(activity["timestamps"]["start"], 1_700_000_000_000u64);
        assert!(activity["timestamps"].get("end").is_none());
        assert_eq!(activity["assets"]["large_image"], "youtube");
        assert_eq!(activity["assets"]["large_text"], "YouTube");
        assert!(activity["assets"].get("small_image").is_none());
        assert_eq!(activity["buttons"][0]["label"], "Watch");
        assert_eq!(activity["buttons"][0]["url"], "https://example.com/watch");
        let first_nonce = request["nonce"].clone();
        assert!(first_nonce.is_string());
        write_frame(&mut *stream, OP_FRAME, &success_response(&request));

        // Clearing sends an explicit null activity.
        let (op, request) = read_frame(&mut *stream);
        assert_eq!(op, OP_FRAME);
        assert_eq!(request["cmd"], "SET_ACTIVITY");
        assert!(
            request["args"]
                .as_object()
                .unwrap()
                .contains_key("activity")
        );
        assert!(request["args"]["activity"].is_null());
        assert_ne!(request["nonce"], first_nonce);
        write_frame(&mut *stream, OP_FRAME, &success_response(&request));
    });

    let mut client = DiscordClient::connect(CLIENT_ID, Some(server.path())).expect("connect");
    assert_eq!(client.path(), server.path());
    client.set_activity(Some(&sample_activity())).unwrap();
    client.set_activity(None).unwrap();
    server.join();
}

#[test]
fn answers_pings_and_ignores_unrelated_frames() {
    let server = MockServer::start(|mut stream| {
        // Ping before READY must be answered while the handshake waits.
        let (op, _) = read_frame(&mut *stream);
        assert_eq!(op, OP_HANDSHAKE);
        write_frame(
            &mut *stream,
            OP_PING,
            &json!({ "nonce": "ping-before-ready" }),
        );
        let (op, pong) = read_frame(&mut *stream);
        assert_eq!(op, OP_PONG);
        assert_eq!(pong, json!({ "nonce": "ping-before-ready" }));
        write_frame(
            &mut *stream,
            OP_FRAME,
            &json!({ "cmd": "DISPATCH", "evt": "SOMETHING_ELSE" }),
        );
        write_frame(
            &mut *stream,
            OP_FRAME,
            &json!({ "cmd": "DISPATCH", "evt": "READY", "data": {} }),
        );

        let (op, request) = read_frame(&mut *stream);
        assert_eq!(op, OP_FRAME);
        // A dispatch for someone else, a ping, then the real answer.
        write_frame(
            &mut *stream,
            OP_FRAME,
            &json!({ "cmd": "DISPATCH", "evt": "ACTIVITY_SPECTATE", "nonce": "someone-else" }),
        );
        write_frame(
            &mut *stream,
            OP_PING,
            &json!({ "nonce": "ping-during-set" }),
        );
        let (op, pong) = read_frame(&mut *stream);
        assert_eq!(op, OP_PONG);
        assert_eq!(pong, json!({ "nonce": "ping-during-set" }));
        write_frame(&mut *stream, OP_FRAME, &success_response(&request));
    });

    let mut client = DiscordClient::connect(CLIENT_ID, Some(server.path())).expect("connect");
    client.set_activity(Some(&sample_activity())).unwrap();
    server.join();
}

#[test]
fn discord_error_frames_become_errors() {
    let server = MockServer::start(|mut stream| {
        expect_handshake(&mut *stream);
        let (_, request) = read_frame(&mut *stream);
        write_frame(
            &mut *stream,
            OP_FRAME,
            &json!({
                "cmd": "SET_ACTIVITY",
                "evt": "ERROR",
                "data": { "code": 4000, "message": "child \"details\" is too long" },
                "nonce": request["nonce"].clone(),
            }),
        );
    });

    let mut client = DiscordClient::connect(CLIENT_ID, Some(server.path())).expect("connect");
    let err = match client.set_activity(Some(&sample_activity())) {
        Ok(()) => panic!("Discord rejected the activity, the client should fail"),
        Err(err) => err,
    };
    match &err {
        DiscordError::Discord { code, message } => {
            assert_eq!(*code, 4000);
            assert_eq!(message, "child \"details\" is too long");
        }
        other => panic!("expected a Discord error, got {other:?}"),
    }
    assert_eq!(
        err.to_string(),
        "Discord rejected the activity: child \"details\" is too long (code 4000)"
    );
    server.join();
}

#[test]
fn handshake_error_frame_is_reported() {
    let server = MockServer::start(|mut stream| {
        let (op, _) = read_frame(&mut *stream);
        assert_eq!(op, OP_HANDSHAKE);
        write_frame(
            &mut *stream,
            OP_FRAME,
            &json!({
                "cmd": "DISPATCH",
                "evt": "ERROR",
                "data": { "code": 4000, "message": "Invalid Client ID" },
            }),
        );
    });

    let err = match DiscordClient::connect(CLIENT_ID, Some(server.path())) {
        Ok(_) => panic!("the handshake should fail"),
        Err(err) => err,
    };
    assert!(matches!(&err, DiscordError::Discord { code: 4000, .. }));
    assert!(err.to_string().contains("Invalid Client ID"));
    server.join();
}

#[test]
fn close_frame_during_handshake_is_a_protocol_error() {
    let server = MockServer::start(|mut stream| {
        let _ = read_frame(&mut *stream);
        write_frame(
            &mut *stream,
            2,
            &json!({ "code": 4000, "message": "bad client" }),
        );
    });

    let err = match DiscordClient::connect(CLIENT_ID, Some(server.path())) {
        Ok(_) => panic!("the handshake should fail"),
        Err(err) => err,
    };
    assert!(matches!(err, DiscordError::Protocol(_)));
    assert!(
        err.to_string()
            .contains("closed the connection during the handshake: bad client")
    );
    server.join();
}

#[test]
fn oversized_and_malformed_frames_are_rejected() {
    let oversized = MockServer::start(|mut stream| {
        let _ = read_frame(&mut *stream);
        let mut head = Vec::new();
        head.extend_from_slice(&OP_FRAME.to_le_bytes());
        head.extend_from_slice(&((MAX_FRAME_BYTES + 1) as u32).to_le_bytes());
        stream.write_all(&head).unwrap();
        stream.flush().unwrap();
    });
    let err = match DiscordClient::connect(CLIENT_ID, Some(oversized.path())) {
        Ok(_) => panic!("an oversized frame should fail"),
        Err(err) => err,
    };
    assert!(err.to_string().contains("too large"), "{err}");
    oversized.join();

    let malformed = MockServer::start(|mut stream| {
        let _ = read_frame(&mut *stream);
        write_frame(
            &mut *stream,
            OP_FRAME,
            &json!("not an object is fine, but this is not JSON below"),
        );
        let body = b"oops";
        stream.write_all(&OP_FRAME.to_le_bytes()).unwrap();
        stream
            .write_all(&(body.len() as u32).to_le_bytes())
            .unwrap();
        stream.write_all(body).unwrap();
        stream.flush().unwrap();
    });
    let err = match DiscordClient::connect(CLIENT_ID, Some(malformed.path())) {
        Ok(_) => panic!("a malformed frame should fail"),
        Err(err) => err,
    };
    // The first frame is valid JSON and simply ignored while waiting for READY;
    // the second one is not valid JSON and must be reported.
    assert!(err.to_string().contains("invalid JSON frame"), "{err}");
    malformed.join();
}

#[test]
fn sink_sends_changes_refreshes_and_clears() {
    let server = MockServer::start(|mut stream| {
        expect_handshake(&mut *stream);
        for _ in 0..4 {
            let (op, request) = read_frame(&mut *stream);
            assert_eq!(op, OP_FRAME);
            assert_eq!(request["cmd"], "SET_ACTIVITY");
            write_frame(&mut *stream, OP_FRAME, &success_response(&request));
        }
    });

    let mut sink = DiscordSink::new(CLIENT_ID, Some(server.path().to_path_buf()));
    assert!(!sink.is_connected());
    let activity = sample_activity();

    assert_eq!(sink.apply(Some(&activity), 1_000), Delivery::Sent);
    assert!(sink.is_connected());
    assert_eq!(sink.apply(Some(&activity), 2_000), Delivery::Unchanged);
    assert_eq!(
        sink.apply(Some(&activity), 1_000 + RESEND_MS),
        Delivery::Refreshed
    );

    let mut other = activity.clone();
    other.details = Some("Another video".into());
    assert_eq!(
        sink.apply(Some(&other), 1_000 + RESEND_MS + 1),
        Delivery::Sent
    );
    assert_eq!(sink.apply(None, 1_000 + RESEND_MS + 2), Delivery::Cleared);
    assert_eq!(sink.apply(None, 1_000 + RESEND_MS + 3), Delivery::Unchanged);
    assert!(sink.is_connected());
    server.join();
}

#[test]
fn sink_reconnects_after_discord_restarts() {
    // First Discord answers once and then hangs up.
    let first = MockServer::start(|mut stream| {
        expect_handshake(&mut *stream);
        let (_, request) = read_frame(&mut *stream);
        write_frame(&mut *stream, OP_FRAME, &success_response(&request));
    });
    let path = first.path().to_path_buf();
    let mut sink = DiscordSink::new(CLIENT_ID, Some(path.clone()));
    let activity = sample_activity();
    assert_eq!(sink.apply(Some(&activity), 1_000), Delivery::Sent);
    first.join();

    // The next heartbeat finds the pipe gone, fails, and schedules a retry.
    let failed = sink.apply(Some(&activity), 1_000 + RESEND_MS);
    assert!(matches!(failed, Delivery::Waiting(_)), "{failed:?}");
    assert!(!sink.is_connected());
    assert!(sink.last_error().is_some());
    // Before the retry time nothing is attempted.
    let waiting = sink.apply(Some(&activity), 1_000 + RESEND_MS + 10);
    assert!(matches!(waiting, Delivery::Waiting(_)));

    // Second Discord instance at the same endpoint.
    #[cfg(windows)]
    let second = MockServer::start_at(&path, |mut stream| {
        expect_handshake(&mut *stream);
        let (_, request) = read_frame(&mut *stream);
        write_frame(&mut *stream, OP_FRAME, &success_response(&request));
    });
    #[cfg(unix)]
    let second = {
        let _ = std::fs::remove_file(&path);
        MockServer::start_at(&path, |mut stream| {
            expect_handshake(&mut *stream);
            let (_, request) = read_frame(&mut *stream);
            write_frame(&mut *stream, OP_FRAME, &success_response(&request));
        })
    };

    // After the backoff (5 s) the sink reconnects and re-sends the activity.
    let retry_at = 1_000 + RESEND_MS + 5_000;
    assert_eq!(sink.apply(Some(&activity), retry_at), Delivery::Sent);
    assert!(sink.is_connected());
    assert!(sink.last_error().is_none());
    second.join();
}
