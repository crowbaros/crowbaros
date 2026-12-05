// SPDX-License-Identifier: MIT
//! Client for Base's root helper service (`crowbar-root-helper`, ADR 0054).

use crate::error::{ActionError, ErrorKind};
use crowbar_ipc::frames::{FrameError, FramedStream};
use crowbar_ipc::root_helper::{
    MAX_REPLY_FRAME, OutputStream, PROTOCOL_VERSION, RootAct, RootErrorCode, RootReply, RootRequest,
    resolve_socket_path,
};
use serde_json::Value;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Environment variable set by Lever when running `crowbar` on a thread's behalf.
pub const ENV_THREAD_ID: &str = "CROWBAR_THREAD_ID";

const CALL_TIMEOUT: Duration = Duration::from_secs(10);

/// Returns the default root helper socket path (or `CROWBAR_ROOT_HELPER_SOCKET`
/// when set and non-empty).
pub fn default_socket_path() -> PathBuf {
    resolve_socket_path()
}

/// Reads `CROWBAR_THREAD_ID` from the process environment, treating empty as unset.
pub fn thread_id_from_env() -> Option<String> {
    std::env::var(ENV_THREAD_ID).ok().filter(|s| !s.is_empty())
}

fn map_error_code(code: RootErrorCode) -> ErrorKind {
    match code {
        RootErrorCode::InvalidInput => ErrorKind::InvalidInput,
        RootErrorCode::Conflict => ErrorKind::Conflict,
        RootErrorCode::Unavailable => ErrorKind::Unavailable,
        RootErrorCode::PermissionDenied => ErrorKind::PermissionDenied,
        RootErrorCode::CorruptState => ErrorKind::CorruptState,
        RootErrorCode::IoError => ErrorKind::IoError,
        RootErrorCode::Internal => ErrorKind::Internal,
    }
}

fn map_frame_error(err: FrameError, stage: &str) -> ActionError {
    let pre_handshake = matches!(stage, "connect" | "handshake");
    match err {
        FrameError::Closed => {
            if pre_handshake {
                ActionError::permission_denied(format!(
                    "The root helper refused or closed the connection during {stage}."
                ))
            } else {
                ActionError::unavailable(format!("The root helper disconnected during {stage}."))
            }
        }
        FrameError::TimedOut => {
            ActionError::unavailable(format!("Timed out waiting for the root helper during {stage}."))
        }
        FrameError::VersionMismatch { expected } => {
            ActionError::unavailable(format!("The root helper does not speak protocol version {expected}."))
        }
        FrameError::TooLong { len, limit } => ActionError::corrupt_state(format!(
            "The root helper reply exceeded the frame limit ({len} bytes > {limit})."
        )),
        FrameError::Json(e) => ActionError::corrupt_state(format!("Invalid JSON from the root helper: {e}")),
        FrameError::Io(e) => match e.kind() {
            io::ErrorKind::NotFound | io::ErrorKind::ConnectionRefused => {
                ActionError::unavailable(format!("The root helper is unavailable: {e}"))
            }
            io::ErrorKind::PermissionDenied => {
                ActionError::permission_denied(format!("Permission denied connecting to the root helper: {e}"))
            }
            io::ErrorKind::ConnectionReset | io::ErrorKind::BrokenPipe => {
                if pre_handshake {
                    ActionError::permission_denied(format!(
                        "The root helper refused or closed the connection during {stage}."
                    ))
                } else {
                    ActionError::unavailable(format!("The root helper disconnected during {stage}: {e}"))
                }
            }
            _ => ActionError::io(format!("Root helper I/O error during {stage}: {e}")),
        },
    }
}

/// Sends one typed [`RootRequest`] to the root helper at `socket` and reads its
/// terminal [`RootReply`] (used for fast read-only queries with a 10 s timeout).
pub fn call(socket: &Path, request: &RootRequest) -> Result<RootReply, ActionError> {
    let deadline = Instant::now() + CALL_TIMEOUT;
    let mut framed =
        FramedStream::connect_before(socket, MAX_REPLY_FRAME, deadline).map_err(|e| map_frame_error(e, "connect"))?;
    framed
        .handshake_before(PROTOCOL_VERSION, deadline)
        .map_err(|e| map_frame_error(e, "handshake"))?;
    framed
        .write_frame_before(request, deadline)
        .map_err(|e| map_frame_error(e, "request"))?;
    loop {
        match framed
            .read_frame_before::<RootReply>(deadline)
            .map_err(|e| map_frame_error(e, "reply"))?
        {
            RootReply::Output { .. } | RootReply::Running => continue,
            terminal => return Ok(terminal),
        }
    }
}

/// Sends one typed [`RootRequest`] to the root helper at `socket`, streaming
/// intermediate [`RootReply::Output`] frames to `on_output` with no reply
/// timeout so interactive asks and long-running package transactions can finish.
pub fn call_streaming(
    socket: &Path,
    request: &RootRequest,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<RootReply, ActionError> {
    call_streaming_with_handshake_timeout(socket, request, CALL_TIMEOUT, on_output)
}

fn call_streaming_with_handshake_timeout(
    socket: &Path,
    request: &RootRequest,
    handshake_timeout: Duration,
    mut on_output: impl FnMut(OutputStream, &str),
) -> Result<RootReply, ActionError> {
    let deadline = Instant::now() + handshake_timeout;
    let mut framed =
        FramedStream::connect_before(socket, MAX_REPLY_FRAME, deadline).map_err(|e| map_frame_error(e, "connect"))?;
    framed
        .handshake_before(PROTOCOL_VERSION, deadline)
        .map_err(|e| map_frame_error(e, "handshake"))?;
    framed
        .write_frame_before(request, deadline)
        .map_err(|e| map_frame_error(e, "request"))?;
    // Clear the handshake/request SO_RCVTIMEO so interactive asks and long
    // package downloads never time out waiting for the person or XBPS.
    framed
        .set_read_timeout(None)
        .map_err(|e| ActionError::io(format!("Root helper failed clearing read timeout: {e}")))?;
    loop {
        match framed
            .read_frame::<RootReply>()
            .map_err(|e| map_frame_error(e, "reply"))?
        {
            RootReply::Output { stream, text } => on_output(stream, &text),
            RootReply::Running => {}
            terminal => return Ok(terminal),
        }
    }
}

/// Invokes a named typed OS action (`<thing> <act>`) through the root helper at
/// `socket`, forwarding `CROWBAR_THREAD_ID` when set and non-empty.
pub fn run_action(socket: &Path, thing: &str, act: &str, args: Value) -> Result<Value, ActionError> {
    run_action_with_thread(socket, thing, act, args, thread_id_from_env())
}

/// Same as [`run_action`] with an explicit optional `thread_id` tag.
pub fn run_action_with_thread(
    socket: &Path,
    thing: &str,
    act: &str,
    args: Value,
    thread_id: Option<String>,
) -> Result<Value, ActionError> {
    let thread_id = thread_id.filter(|s| !s.is_empty());
    let req = RootRequest::Act {
        act: RootAct::Action {
            thing: thing.to_string(),
            act: act.to_string(),
            args,
        },
        thread_id,
    };
    match call(socket, &req)? {
        RootReply::Ok { result } => Ok(result),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        RootReply::Status { .. } | RootReply::Output { .. } | RootReply::Running => {
            Err(ActionError::internal("Unexpected reply from the root helper."))
        }
    }
}

/// Invokes a named typed mutating OS action through the root helper at
/// `socket`, streaming command output chunks to `on_output` with no reply timeout.
pub fn run_action_streaming(
    socket: &Path,
    thing: &str,
    act: &str,
    args: Value,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<Value, ActionError> {
    run_action_streaming_with_thread(socket, thing, act, args, thread_id_from_env(), on_output)
}

/// Same as [`run_action_streaming`] with an explicit optional `thread_id` tag.
pub fn run_action_streaming_with_thread(
    socket: &Path,
    thing: &str,
    act: &str,
    args: Value,
    thread_id: Option<String>,
    on_output: impl FnMut(OutputStream, &str),
) -> Result<Value, ActionError> {
    let thread_id = thread_id.filter(|s| !s.is_empty());
    let req = RootRequest::Act {
        act: RootAct::Action {
            thing: thing.to_string(),
            act: act.to_string(),
            args,
        },
        thread_id,
    };
    match call_streaming(socket, &req, on_output)? {
        RootReply::Ok { result } => Ok(result),
        RootReply::Error { code, message } => Err(ActionError::new(map_error_code(code), message)),
        RootReply::Status { .. } | RootReply::Output { .. } | RootReply::Running => {
            Err(ActionError::internal("Unexpected reply from the root helper."))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_ipc::frames;
    use crowbar_ipc::root_helper::MAX_REQUEST_FRAME;
    use serde_json::json;
    use std::os::unix::net::UnixListener;
    use std::sync::atomic::{AtomicU64, Ordering};

    static SEQ: AtomicU64 = AtomicU64::new(0);

    #[test]
    fn call_streaming_clears_handshake_timeout_for_slow_interactive_ask() {
        let sock = PathBuf::from("/tmp").join(format!(
            "cb-actions-rh-stream-{}-{}.sock",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_file(&sock);
        let listener = UnixListener::bind(&sock).unwrap();

        let server = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let deadline = Instant::now() + Duration::from_secs(3);
            let mut framed = FramedStream::from_stream(stream, MAX_REQUEST_FRAME);
            let hello = framed.read_frame_bytes_before(deadline).unwrap();
            assert!(frames::states_version(&hello, PROTOCOL_VERSION));
            framed
                .write_frame_before(&json!({ "version": PROTOCOL_VERSION }), deadline)
                .unwrap();
            let _req: RootRequest = framed.read_frame_before(deadline).unwrap();
            // Sleep well past the 150 ms handshake timeout before emitting output and terminal reply.
            std::thread::sleep(Duration::from_millis(320));
            framed
                .write_frame_before(
                    &RootReply::Output {
                        stream: OutputStream::Stdout,
                        text: "ok\n".into(),
                    },
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap();
            framed
                .write_frame_before(
                    &RootReply::Ok {
                        result: json!({ "done": true }),
                    },
                    Instant::now() + Duration::from_secs(2),
                )
                .unwrap();
        });

        let mut chunks = Vec::new();
        let reply = call_streaming_with_handshake_timeout(
            &sock,
            &RootRequest::Status { thread_id: None },
            Duration::from_millis(150),
            |stream, text| chunks.push((stream, text.to_string())),
        )
        .expect("call_streaming must not inherit handshake SO_RCVTIMEO");
        server.join().unwrap();
        let _ = std::fs::remove_file(&sock);

        assert_eq!(chunks, vec![(OutputStream::Stdout, "ok\n".to_string())]);
        assert_eq!(
            reply,
            RootReply::Ok {
                result: json!({ "done": true })
            }
        );
    }
}
