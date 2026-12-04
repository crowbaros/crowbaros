//! Helper client invoked by `foot`'s `pipe-visible` and `pipe-scrollback`
//! key bindings (`crowbar-lever foot-pipe <visible|scrollback>`).
//!
//! Reads terminal plain text from standard input within a strict byte bound
//! (first 64 KiB for `visible`, most recent 64 KiB for `scrollback`) and sends
//! it to Lever's `SO_PEERCRED`-checked person socket.

use crate::fulcrum::CLIPBOARD_TEXT_CAP;
use crate::version::PROTOCOL_VERSION;
use crowbar_ipc::frames::{self, DEFAULT_MAX_FRAME};
use serde_json::{Value, json};
use std::io::{self, Read};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Scope label for `foot`'s `pipe-visible` binding.
pub const SCOPE_VISIBLE: &str = "visible";
/// Scope label for `foot`'s `pipe-scrollback` binding.
pub const SCOPE_SCROLLBACK: &str = "scrollback";

/// Upper bound on total bytes drained from `foot`'s pipe so a runaway producer
/// cannot keep the helper running indefinitely. If scrollback ever exceeds
/// this ceiling, the helper keeps the most recent 64 KiB up to this limit and
/// marks the output truncated.
const MAX_DRAIN_BYTES: u64 = 64 * 1024 * 1024;
/// Read/write timeout when delivering piped text to Lever's person socket.
const PIPE_SOCKET_TIMEOUT: Duration = Duration::from_secs(2);

/// Bounded UTF-8 text captured from `foot`'s pipe standard input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CapturedPipeText {
    pub text: String,
    pub truncated: bool,
    pub total_bytes: u64,
}

/// Entry point for `crowbar-lever foot-pipe <visible|scrollback>`.
pub fn run_foot_pipe(scope: &str) -> Result<(), String> {
    if !matches!(scope, SCOPE_VISIBLE | SCOPE_SCROLLBACK) {
        return Err(format!(
            "foot-pipe scope must be '{SCOPE_VISIBLE}' or '{SCOPE_SCROLLBACK}', got {scope:?}"
        ));
    }
    let stdin = io::stdin();
    let captured = read_bounded_terminal_input(stdin.lock(), scope, CLIPBOARD_TEXT_CAP)?;
    let socket = default_person_socket_path();
    send_terminal_text(&socket, scope, &captured)
}

/// Resolves Lever's person socket path for the current person account, matching
/// `crowbar-agent`: `$CROWBAR_LEVER_SOCKET`, then `$XDG_RUNTIME_DIR/crowbar-lever/person`,
/// then `/run/user/<euid>/crowbar-lever/person`.
pub fn default_person_socket_path() -> PathBuf {
    if let Some(explicit) = std::env::var_os("CROWBAR_LEVER_SOCKET").filter(|v| !v.is_empty()) {
        return PathBuf::from(explicit);
    }
    let runtime = std::env::var_os("XDG_RUNTIME_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            // SAFETY: `geteuid` has no preconditions and returns the effective UID.
            let uid = unsafe { libc::geteuid() };
            PathBuf::from(format!("/run/user/{uid}"))
        });
    runtime.join("crowbar-lever/person")
}

/// Reads plain terminal text from `reader` within `cap` bytes on valid UTF-8
/// boundaries. For `visible`, retains the head up to `cap` bytes; for
/// `scrollback`, retains the most recent (tail) `cap` bytes so the latest
/// terminal output is preserved.
pub fn read_bounded_terminal_input<R: Read>(
    mut reader: R,
    scope: &str,
    cap: usize,
) -> Result<CapturedPipeText, String> {
    let mut chunk = [0u8; 8192];
    let mut total_bytes: u64 = 0;

    if scope == SCOPE_SCROLLBACK {
        // Keep a rolling window of at most `cap * 2` bytes and compact back to
        // `cap + 4` whenever it grows, giving O(1) memory even on huge scrollback.
        let keep = cap.saturating_add(4);
        let compact_at = keep.saturating_mul(2).max(16 * 1024);
        let mut window: Vec<u8> = Vec::with_capacity(keep.min(64 * 1024 + 4));
        let mut drained_cap_hit = false;

        loop {
            let n = match reader.read(&mut chunk) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("failed reading terminal pipe stdin: {e}")),
            };
            if n == 0 {
                break;
            }
            let take = ((MAX_DRAIN_BYTES.saturating_sub(total_bytes)) as usize).min(n);
            total_bytes = total_bytes.saturating_add(take as u64);
            if take > 0 {
                window.extend_from_slice(&chunk[..take]);
                if window.len() > compact_at {
                    let drop_n = window.len().saturating_sub(keep);
                    window.drain(..drop_n);
                }
            }
            if total_bytes >= MAX_DRAIN_BYTES {
                drained_cap_hit = true;
                break;
            }
        }

        let truncated = drained_cap_hit || total_bytes > cap as u64;
        let slice = if window.len() > cap {
            let mut start = window.len() - cap;
            // Advance past at most 3 leading UTF-8 continuation bytes so we
            // start cleanly at a valid sequence boundary without discarding
            // an arbitrarily long run of malformed bytes.
            let max_start = (start + 3).min(window.len());
            while start < max_start && (window[start] & 0xC0) == 0x80 {
                start += 1;
            }
            &window[start..]
        } else {
            &window[..]
        };
        let text = String::from_utf8_lossy(slice).into_owned();
        let (text, final_trunc) = trim_utf8_tail_cap(text, cap, truncated);
        Ok(CapturedPipeText {
            text,
            truncated: final_trunc,
            total_bytes,
        })
    } else {
        let keep = cap.saturating_add(4);
        let mut buf: Vec<u8> = Vec::with_capacity(keep.min(64 * 1024 + 4));
        let mut drained_cap_hit = false;

        loop {
            let n = match reader.read(&mut chunk) {
                Ok(n) => n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(format!("failed reading terminal pipe stdin: {e}")),
            };
            if n == 0 {
                break;
            }
            let take = ((MAX_DRAIN_BYTES.saturating_sub(total_bytes)) as usize).min(n);
            total_bytes = total_bytes.saturating_add(take as u64);
            if buf.len() < keep && take > 0 {
                let want = (keep - buf.len()).min(take);
                buf.extend_from_slice(&chunk[..want]);
            }
            if total_bytes >= MAX_DRAIN_BYTES {
                drained_cap_hit = true;
                break;
            }
        }

        let truncated = drained_cap_hit || total_bytes > cap as u64;
        let mut end = buf.len().min(cap);
        if end < buf.len() {
            // Back off at most 3 bytes for a trailing partial multi-byte UTF-8
            // sequence so a long run of invalid continuation bytes cannot back
            // `end` all the way to zero.
            let min_end = end.saturating_sub(3);
            while end > min_end && (buf[end] & 0xC0) == 0x80 {
                end -= 1;
            }
        }
        let text = String::from_utf8_lossy(&buf[..end]).into_owned();
        let (text, final_trunc) = trim_utf8_head_cap(text, cap, truncated);
        Ok(CapturedPipeText {
            text,
            truncated: final_trunc,
            total_bytes,
        })
    }
}

fn trim_utf8_head_cap(text: String, cap: usize, already_truncated: bool) -> (String, bool) {
    if text.len() <= cap {
        return (text, already_truncated);
    }
    let mut end = cap;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (text[..end].to_string(), true)
}

fn trim_utf8_tail_cap(text: String, cap: usize, already_truncated: bool) -> (String, bool) {
    if text.len() <= cap {
        return (text, already_truncated);
    }
    let mut start = text.len() - cap;
    while start < text.len() && !text.is_char_boundary(start) {
        start += 1;
    }
    (text[start..].to_string(), true)
}

/// Delivers `captured` terminal text to Lever's person socket over protocol v1.
pub fn send_terminal_text(socket_path: &Path, scope: &str, captured: &CapturedPipeText) -> Result<(), String> {
    let mut stream =
        UnixStream::connect(socket_path).map_err(|e| format!("could not connect to {}: {e}", socket_path.display()))?;
    let _ = stream.set_read_timeout(Some(PIPE_SOCKET_TIMEOUT));
    let _ = stream.set_write_timeout(Some(PIPE_SOCKET_TIMEOUT));

    frames::state_version(&mut stream, PROTOCOL_VERSION as u32, DEFAULT_MAX_FRAME)
        .map_err(|e| format!("Lever person socket handshake failed: {e}"))?;

    let req = json!({
        "op": "terminal-text",
        "scope": scope,
        "text": captured.text,
        "truncated": captured.truncated,
        "total_bytes": captured.total_bytes,
    });
    frames::write_frame(&mut stream, &req).map_err(|e| format!("failed to send terminal text to Lever: {e}"))?;
    let reply: Value = frames::read_frame(&mut stream, DEFAULT_MAX_FRAME)
        .map_err(|e| format!("failed reading Lever reply on person socket: {e}"))?;
    if reply.get("reply").and_then(Value::as_str) == Some("error") {
        let msg = reply
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("Lever rejected terminal text");
        return Err(msg.to_string());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;
    use std::thread;

    #[test]
    fn visible_keeps_head_on_utf8_boundary_and_counts_total_bytes() {
        let input = "é".repeat(40); // 80 bytes
        let cap = 25;
        let out = read_bounded_terminal_input(input.as_bytes(), SCOPE_VISIBLE, cap).unwrap();
        assert!(out.truncated);
        assert_eq!(out.total_bytes, 80);
        assert!(out.text.len() <= cap);
        assert_eq!(out.text, "é".repeat(12));
    }

    #[test]
    fn scrollback_keeps_tail_on_utf8_boundary_and_counts_total_bytes() {
        let input = format!("OLD_PREFIX_{}_NEW_TAIL", "é".repeat(40));
        let cap = 24;
        let out = read_bounded_terminal_input(input.as_bytes(), SCOPE_SCROLLBACK, cap).unwrap();
        assert!(out.truncated);
        assert_eq!(out.total_bytes, input.len() as u64);
        assert!(out.text.len() <= cap);
        assert!(out.text.ends_with("_NEW_TAIL"), "got: {:?}", out.text);
        assert!(!out.text.contains("OLD_PREFIX"), "got: {:?}", out.text);
    }

    #[test]
    fn small_and_empty_inputs_are_not_truncated() {
        let empty = read_bounded_terminal_input(&[][..], SCOPE_VISIBLE, 1024).unwrap();
        assert_eq!(
            empty,
            CapturedPipeText {
                text: String::new(),
                truncated: false,
                total_bytes: 0,
            }
        );
        let small = read_bounded_terminal_input(b"hello\nworld\n".as_slice(), SCOPE_SCROLLBACK, 1024).unwrap();
        assert_eq!(small.text, "hello\nworld\n");
        assert!(!small.truncated);
        assert_eq!(small.total_bytes, 12);
    }

    #[test]
    fn send_terminal_text_speaks_protocol_v1_to_person_socket() {
        let dir = std::env::temp_dir().join(format!("crowbar-foot-pipe-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join("person");
        let listener = UnixListener::bind(&sock_path).unwrap();

        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let ver: Value = frames::read_frame(&mut stream, DEFAULT_MAX_FRAME).unwrap();
            assert_eq!(ver["version"], PROTOCOL_VERSION);
            frames::write_frame(&mut stream, &json!({ "version": PROTOCOL_VERSION })).unwrap();
            let req: Value = frames::read_frame(&mut stream, DEFAULT_MAX_FRAME).unwrap();
            frames::write_frame(&mut stream, &json!({ "reply": "ok", "accepted": true })).unwrap();
            req
        });

        let captured = CapturedPipeText {
            text: "line 1\nline 2\n".to_string(),
            truncated: false,
            total_bytes: 14,
        };
        send_terminal_text(&sock_path, SCOPE_VISIBLE, &captured).unwrap();
        let req = server.join().unwrap();
        assert_eq!(req["op"], "terminal-text");
        assert_eq!(req["scope"], "visible");
        assert_eq!(req["text"], "line 1\nline 2\n");
        assert_eq!(req["truncated"], false);
        assert_eq!(req["total_bytes"], 14);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn retries_on_eintr_and_bounds_invalid_utf8_continuation_runs() {
        struct InterruptingReader<'a> {
            data: &'a [u8],
            pos: usize,
            interrupted_once: bool,
        }
        impl Read for InterruptingReader<'_> {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                if !self.interrupted_once {
                    self.interrupted_once = true;
                    return Err(io::Error::new(io::ErrorKind::Interrupted, "eintr"));
                }
                if self.pos >= self.data.len() {
                    return Ok(0);
                }
                let n = (self.data.len() - self.pos).min(buf.len());
                buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }

        let mut invalid = vec![0x80u8; 32];
        invalid.extend_from_slice(b"tail");
        let vis = read_bounded_terminal_input(
            InterruptingReader {
                data: &invalid,
                pos: 0,
                interrupted_once: false,
            },
            SCOPE_VISIBLE,
            16,
        )
        .unwrap();
        assert!(vis.truncated);
        assert!(vis.text.len() <= 16);
        assert!(!vis.text.is_empty());

        let sb = read_bounded_terminal_input(
            InterruptingReader {
                data: &invalid,
                pos: 0,
                interrupted_once: false,
            },
            SCOPE_SCROLLBACK,
            16,
        )
        .unwrap();
        assert!(sb.truncated);
        assert!(sb.text.len() <= 16);
        assert!(sb.text.ends_with("tail"));
    }
}
