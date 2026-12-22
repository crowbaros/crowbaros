// SPDX-License-Identifier: MIT
//! Bounded newline-delimited JSON RPC over Unix stream sockets.

use serde::Serialize;
use serde::de::DeserializeOwned;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

/// Maximum encoded newline-terminated JSON request accepted by Base's launcher
/// service on the person's launch socket, shared between `crowbar-launcher`
/// and `crowbar-actions`.
pub const MAX_LAUNCH_REQUEST_BYTES: usize = 64 * 1024;

/// Errors returned by bounded newline-JSON exchanges.
#[derive(Debug)]
pub enum LineError {
    /// Connecting to the Unix socket failed.
    Connect(io::Error),
    /// Reading, writing, or configuring socket timeouts failed.
    Io(io::Error),
    /// Reply exceeded the configured byte limit without ending in `\n`.
    Oversized { limit: usize },
    /// Peer closed the connection before sending a complete newline-terminated line.
    Incomplete,
    /// Request or reply JSON serialization/deserialization failed.
    Json(serde_json::Error),
}

impl fmt::Display for LineError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Connect(err) => write!(f, "could not connect to socket: {err}"),
            Self::Io(err) => write!(f, "socket I/O failed: {err}"),
            Self::Oversized { limit } => {
                write!(f, "reply exceeded maximum size of {limit} bytes")
            }
            Self::Incomplete => f.write_str("peer returned an incomplete reply"),
            Self::Json(err) => write!(f, "invalid JSON: {err}"),
        }
    }
}

impl std::error::Error for LineError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Connect(err) | Self::Io(err) => Some(err),
            Self::Json(err) => Some(err),
            Self::Oversized { .. } | Self::Incomplete => None,
        }
    }
}

/// Reads one `\n`-terminated line of at most `max_bytes` bytes (including the
/// trailing `\n`) from an existing [`BufRead`] and returns the bytes before `\n`.
///
/// When `wipe_on_error` is `true`, any partial bytes buffered before an I/O,
/// EOF, or size error are zeroed via [`crate::secret::wipe`] before returning.
pub fn read_buffered_bounded_bytes(
    reader: &mut impl BufRead,
    max_bytes: usize,
    wipe_on_error: bool,
) -> Result<Vec<u8>, LineError> {
    let mut buf = Vec::new();
    let limit = (max_bytes as u64).saturating_add(1);
    let read = match reader.take(limit).read_until(b'\n', &mut buf) {
        Ok(read) => read,
        Err(err) => {
            if wipe_on_error {
                crate::secret::wipe(&mut buf);
            }
            return Err(LineError::Io(err));
        }
    };
    let fail = |buf: &mut Vec<u8>, err: LineError| {
        if wipe_on_error {
            crate::secret::wipe(buf);
        }
        Err(err)
    };
    if read == 0 {
        return fail(&mut buf, LineError::Incomplete);
    }
    if buf.len() > max_bytes {
        return fail(&mut buf, LineError::Oversized { limit: max_bytes });
    }
    if !buf.ends_with(b"\n") {
        return fail(&mut buf, LineError::Incomplete);
    }
    buf.pop();
    Ok(buf)
}

/// Reads one newline-terminated line of at most `max_bytes` bytes (including
/// the trailing `\n`). Returns the line without its trailing `\n` (or `\r\n`).
///
/// This helper wraps `reader` in a temporary [`BufReader`] and may buffer and
/// discard bytes arriving after the first `\n`. Use it only for one-shot
/// request/reply exchanges, not multi-line streaming over a shared reader.
pub fn read_bounded_line(reader: impl Read, max_bytes: usize) -> Result<String, LineError> {
    let mut reader = BufReader::new(reader);
    let mut buf = read_buffered_bounded_bytes(&mut reader, max_bytes, false)?;
    if buf.ends_with(b"\r") {
        buf.pop();
    }
    String::from_utf8(buf).map_err(|err| LineError::Io(io::Error::new(io::ErrorKind::InvalidData, err)))
}

/// Serializes `req` as a single JSON line and writes it to `writer`.
///
/// The serialized write buffer is pre-sized to avoid typical reallocations and
/// cleared with a best-effort zero pass before drop (including on write error).
pub fn write_json_line<Req: Serialize + ?Sized>(writer: &mut impl Write, req: &Req) -> Result<(), LineError> {
    let mut body = Vec::with_capacity(256);
    let encoded = serde_json::to_writer(&mut body, req);
    if let Err(err) = encoded {
        crate::secret::wipe(&mut body);
        return Err(LineError::Json(err));
    }
    body.push(b'\n');
    let sent = writer.write_all(&body);
    crate::secret::wipe(&mut body);
    sent.map_err(LineError::Io)
}

/// The longest request line Base's unlock helper and launcher read, newline
/// included.
pub const MAX_REQUEST: usize = 4096;

/// One request line of at most `max` bytes, ended by a newline, as the
/// sockets of Base's unlock helper and launcher read one.
pub fn read_request_line(stream: &mut impl Read, max: usize) -> Result<Vec<u8>, String> {
    read_buffered_request_line(&mut BufReader::new(stream), max)
}

/// One request line of at most `max` bytes, ended by a newline, from a
/// reader that keeps what follows the line.
pub fn read_buffered_request_line(stream: &mut impl BufRead, max: usize) -> Result<Vec<u8>, String> {
    read_buffered_bounded_bytes(stream, max, true).map_err(|e| e.to_string())
}

/// A request line as a JSON object.
pub fn parse_request_object(line: &[u8]) -> Result<serde_json::Map<String, serde_json::Value>, String> {
    match serde_json::from_slice(line).map_err(|e| e.to_string())? {
        serde_json::Value::Object(object) => Ok(object),
        _ => Err("Request must be an object".into()),
    }
}

/// The one-line reply for a refused or failed request.
pub fn refusal(error: impl std::fmt::Display) -> serde_json::Value {
    serde_json::json!({"ok": false, "error": error.to_string()})
}

/// Sends one newline-delimited JSON request over an already-connected
/// [`UnixStream`] and reads one bounded newline-delimited JSON reply.
///
/// The serialized request buffer is cleared with a best-effort zero pass before
/// reading the reply. Callers handling secrets that must be cleared before the
/// reply wait (such as passwords) should call [`write_json_line`], zero their
/// secret, and then call [`read_bounded_line`].
///
/// With `None` for `read_timeout` the reply is waited for without a limit,
/// whatever limit the stream had.
pub fn line_exchange_stream<Req, Resp>(
    stream: &mut UnixStream,
    req: &Req,
    max_bytes: usize,
    read_timeout: impl Into<Option<Duration>>,
    write_timeout: Duration,
) -> Result<Resp, LineError>
where
    Req: Serialize + ?Sized,
    Resp: DeserializeOwned,
{
    stream.set_read_timeout(read_timeout.into()).map_err(LineError::Io)?;
    stream.set_write_timeout(Some(write_timeout)).map_err(LineError::Io)?;

    write_json_line(stream, req)?;

    let line = read_bounded_line(&*stream, max_bytes)?;
    serde_json::from_str(&line).map_err(LineError::Json)
}

/// Connects to `path`, sends one newline-delimited JSON request, and reads one
/// bounded newline-delimited JSON reply, with separate read and write timeouts.
/// With `None` for `read_timeout` the reply is waited for without a limit.
pub fn line_exchange_with_timeouts<Req, Resp>(
    path: &Path,
    req: &Req,
    max_bytes: usize,
    read_timeout: impl Into<Option<Duration>>,
    write_timeout: Duration,
) -> Result<Resp, LineError>
where
    Req: Serialize + ?Sized,
    Resp: DeserializeOwned,
{
    let mut stream = UnixStream::connect(path).map_err(LineError::Connect)?;
    line_exchange_stream(&mut stream, req, max_bytes, read_timeout, write_timeout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{Value, json};
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        PathBuf::from("/tmp").join(format!("crowbar-ipc-line-{}-{label}-{id}.sock", std::process::id()))
    }

    #[test]
    fn line_exchange_roundtrips_json() {
        let path = temp_sock("ok");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let req = read_bounded_line(&stream, 4096).unwrap();
            let parsed: Value = serde_json::from_str(&req).unwrap();
            assert_eq!(parsed, json!({ "op": "ping" }));
            stream.write_all(b"{\"reply\":\"pong\"}\n").unwrap();
        });

        let timeout = Duration::from_secs(2);
        let reply: Value =
            line_exchange_with_timeouts(&path, &json!({ "op": "ping" }), 4096, timeout, timeout).unwrap();
        assert_eq!(reply, json!({ "reply": "pong" }));
        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn no_read_timeout_waits_past_the_limit_the_stream_had() {
        let (mut client, server) = UnixStream::pair().unwrap();
        client.set_read_timeout(Some(Duration::from_millis(1))).unwrap();
        let answers = std::thread::spawn(move || {
            let _ = read_bounded_line(&server, 4096);
            std::thread::sleep(Duration::from_millis(100));
            (&server).write_all(b"{\"reply\":\"late\"}\n").unwrap();
        });
        let ask = json!({ "op": "ping" });
        let reply: Value = line_exchange_stream(&mut client, &ask, 4096, None, Duration::from_secs(2)).unwrap();
        assert_eq!(reply, json!({ "reply": "late" }));
        answers.join().unwrap();
    }

    #[test]
    fn line_exchange_rejects_oversized_and_incomplete_replies() {
        let (mut client, mut server) = UnixStream::pair().unwrap();
        let handle = std::thread::spawn(move || {
            let _ = read_bounded_line(&server, 4096);
            let huge = vec![b'x'; 128];
            let _ = server.write_all(&huge);
        });
        let err = line_exchange_stream::<Value, Value>(
            &mut client,
            &json!({ "op": "test" }),
            64,
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(matches!(err, LineError::Oversized { limit: 64 }), "{err:?}");
        handle.join().unwrap();

        let (mut client, mut server) = UnixStream::pair().unwrap();
        let handle = std::thread::spawn(move || {
            let _ = read_bounded_line(&server, 4096);
            server.write_all(b"{\"ok\":true}").unwrap();
        });
        let err = line_exchange_stream::<Value, Value>(
            &mut client,
            &json!({ "op": "test" }),
            64,
            Duration::from_secs(2),
            Duration::from_secs(2),
        )
        .unwrap_err();
        assert!(matches!(err, LineError::Incomplete), "{err:?}");
        handle.join().unwrap();
    }

    #[test]
    fn line_exchange_reports_connect_error_for_missing_socket() {
        let path = temp_sock("missing");
        let _ = std::fs::remove_file(&path);
        let timeout = Duration::from_secs(1);
        let err = line_exchange_with_timeouts::<Value, Value>(&path, &json!({}), 1024, timeout, timeout).unwrap_err();
        assert!(matches!(err, LineError::Connect(_)), "{err:?}");
    }

    #[test]
    fn read_bounded_line_classifies_oversized_multibyte_utf8_as_oversized() {
        let payload = "ééééé\n";
        let err = read_bounded_line(payload.as_bytes(), 9).unwrap_err();
        assert!(matches!(err, LineError::Oversized { limit: 9 }), "{err:?}");

        let ok = read_bounded_line(b"{\"ok\":true}\n".as_slice(), usize::MAX).unwrap();
        assert_eq!(ok, "{\"ok\":true}");
    }

    #[test]
    fn read_buffered_bounded_bytes_preserves_remaining_stream_and_bounds() {
        let mut reader = BufReader::new(b"first\nsecond\n".as_slice());
        assert_eq!(read_buffered_bounded_bytes(&mut reader, 16, true).unwrap(), b"first");
        assert_eq!(read_buffered_bounded_bytes(&mut reader, 16, true).unwrap(), b"second");
        assert!(matches!(
            read_buffered_bounded_bytes(&mut reader, 16, true),
            Err(LineError::Incomplete)
        ));

        let mut short_reader = BufReader::new(b"12345\n".as_slice());
        assert!(matches!(
            read_buffered_bounded_bytes(&mut short_reader, 5, true),
            Err(LineError::Oversized { limit: 5 })
        ));
    }
}
