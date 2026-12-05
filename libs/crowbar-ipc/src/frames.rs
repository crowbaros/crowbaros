// SPDX-License-Identifier: MIT
//! 4-byte big-endian length-prefixed JSON framing, version-1 handshakes,
//! incremental decoding, and monotonic deadline stream I/O.

use crate::secret::Secret;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fmt;
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

/// Protocol version 1 used on Fulcrum's and Lever's framed Unix sockets.
pub const VERSION_1: u32 = 1;

/// Standard frame size limit (4 MiB).
pub const DEFAULT_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Large frame size limit (64 MiB), used by clients that resume long threads.
pub const LARGE_MAX_FRAME: usize = 64 * 1024 * 1024;

/// Error returned when a peer advertises a frame longer than the limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FrameTooLong {
    pub len: usize,
    pub limit: usize,
}

impl fmt::Display for FrameTooLong {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a frame is longer than the {} bytes taken", self.limit)
    }
}

impl std::error::Error for FrameTooLong {}

/// Error returned by framed JSON I/O operations.
#[derive(Debug)]
pub enum FrameError {
    TooLong { len: usize, limit: usize },
    TimedOut,
    Closed,
    VersionMismatch { expected: u32 },
    Json(serde_json::Error),
    Io(io::Error),
}

impl fmt::Display for FrameError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::TooLong { len, limit } => {
                write!(f, "frame too long ({len} bytes, limit {limit})")
            }
            Self::TimedOut => f.write_str("timed out waiting for peer"),
            Self::Closed => f.write_str("peer closed the connection"),
            Self::VersionMismatch { expected } => {
                write!(f, "peer does not speak protocol version {expected}")
            }
            Self::Json(err) => write!(f, "invalid JSON frame: {err}"),
            Self::Io(err) => write!(f, "frame I/O error: {err}"),
        }
    }
}

impl std::error::Error for FrameError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Json(err) => Some(err),
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<FrameTooLong> for FrameError {
    fn from(err: FrameTooLong) -> Self {
        Self::TooLong {
            len: err.len,
            limit: err.limit,
        }
    }
}

impl From<io::Error> for FrameError {
    fn from(err: io::Error) -> Self {
        match err.kind() {
            ErrorKind::TimedOut | ErrorKind::WouldBlock => Self::TimedOut,
            ErrorKind::UnexpectedEof => Self::Closed,
            _ => Self::Io(err),
        }
    }
}

impl From<serde_json::Error> for FrameError {
    fn from(err: serde_json::Error) -> Self {
        Self::Json(err)
    }
}

impl From<FrameError> for io::Error {
    fn from(err: FrameError) -> Self {
        match err {
            FrameError::TooLong { .. } | FrameError::VersionMismatch { .. } => {
                io::Error::new(ErrorKind::InvalidData, err.to_string())
            }
            FrameError::TimedOut => io::Error::new(ErrorKind::TimedOut, err.to_string()),
            FrameError::Closed => io::Error::new(ErrorKind::UnexpectedEof, err.to_string()),
            FrameError::Json(e) => io::Error::from(e),
            FrameError::Io(e) => e,
        }
    }
}

/// Encodes raw payload bytes with a 4-byte unsigned big-endian length prefix.
fn encode_bytes(payload: &[u8]) -> Result<Vec<u8>, FrameError> {
    let len = u32::try_from(payload.len()).map_err(|_| FrameError::TooLong {
        len: payload.len(),
        limit: u32::MAX as usize,
    })?;
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&len.to_be_bytes());
    out.extend_from_slice(payload);
    Ok(out)
}

/// Serializes `message` as JSON and wraps it in a 4-byte big-endian length frame.
pub fn try_encode_frame<T: Serialize + ?Sized>(message: &T) -> Result<Vec<u8>, FrameError> {
    let body = serde_json::to_vec(message)?;
    encode_bytes(&body)
}

/// Serializes `message` as JSON and wraps it in a 4-byte big-endian length frame.
pub fn encode_frame<T: Serialize + ?Sized>(message: &T) -> Vec<u8> {
    try_encode_frame(message).expect("frame JSON serialization failed")
}

/// Writes one JSON message as one length-prefixed frame.
pub fn write_frame<T: Serialize + ?Sized>(stream: &mut impl Write, message: &T) -> io::Result<()> {
    let bytes = try_encode_frame(message).map_err(io::Error::from)?;
    stream.write_all(&bytes)
}

/// Reads one length-prefixed frame payload, rejecting lengths above `max_bytes`
/// before allocating.
pub fn read_frame_bytes(stream: &mut impl Read, max_bytes: usize) -> Result<Vec<u8>, FrameError> {
    let mut header = [0u8; 4];
    stream.read_exact(&mut header)?;
    let len = u32::from_be_bytes(header) as usize;
    if len > max_bytes {
        return Err(FrameError::TooLong { len, limit: max_bytes });
    }
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body)?;
    Ok(body)
}

/// Reads and deserializes one length-prefixed JSON frame.
pub fn read_frame<T: DeserializeOwned>(stream: &mut impl Read, max_bytes: usize) -> Result<T, FrameError> {
    let body = read_frame_bytes(stream, max_bytes)?;
    Ok(serde_json::from_slice(&body)?)
}

/// Returns `true` if `frame` is the exact JSON object `{"version": version}`
/// with no extra fields.
pub fn states_version(frame: &[u8], version: u32) -> bool {
    let Ok(Value::Object(map)) = serde_json::from_slice::<Value>(frame) else {
        return false;
    };
    map.len() == 1 && map.get("version").and_then(Value::as_u64) == Some(u64::from(version))
}

/// Performs the blocking version handshake: sends `{"version": version}`, reads
/// the peer's handshake frame (bounded by `max_bytes`), and verifies an exact
/// match.
pub fn state_version(stream: &mut (impl Read + Write), version: u32, max_bytes: usize) -> Result<(), FrameError> {
    write_frame(stream, &json!({ "version": version })).map_err(FrameError::from)?;
    let body = read_frame_bytes(stream, max_bytes)?;
    if !states_version(&body, version) {
        return Err(FrameError::VersionMismatch { expected: version });
    }
    Ok(())
}

/// Incremental frame decoder that checks advertised frame lengths before
/// buffering an oversized payload.
#[derive(Debug)]
pub struct FrameDecoder {
    limit: usize,
    waiting: Vec<u8>,
}

impl FrameDecoder {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            waiting: Vec::new(),
        }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        self.waiting.extend_from_slice(bytes);
    }

    pub fn pending_len(&self) -> usize {
        self.waiting.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty()
    }

    /// Returns the number of additional bytes still needed to complete the next
    /// frame header or body, or `None` if a complete frame is ready or invalid.
    fn bytes_needed_for_next_frame(&self) -> Option<usize> {
        if self.waiting.len() < 4 {
            return Some(4 - self.waiting.len());
        }
        let header = self.waiting.first_chunk::<4>()?;
        let len = u32::from_be_bytes(*header) as usize;
        if len > self.limit {
            return None;
        }
        (4 + len).checked_sub(self.waiting.len()).filter(|n| *n > 0)
    }

    /// Returns the next complete frame payload, `Ok(None)` if more bytes are
    /// needed, or `Err(FrameTooLong)` as soon as a 4-byte header exceeds
    /// `self.limit`.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameTooLong> {
        let Some(header) = self.waiting.first_chunk::<4>() else {
            return Ok(None);
        };
        let len = u32::from_be_bytes(*header) as usize;
        if len > self.limit {
            return Err(FrameTooLong { len, limit: self.limit });
        }
        if self.waiting.len() < 4 + len {
            return Ok(None);
        }
        let payload = self.waiting[4..4 + len].to_vec();
        self.waiting.drain(..4 + len);
        Ok(Some(payload))
    }
}

#[allow(unsafe_code)]
mod connect_sys {
    use super::FrameError;
    use std::io;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::net::UnixStream;
    use std::path::Path;
    use std::time::{Duration, Instant};

    fn poll_until(fd: RawFd, events: libc::c_short, deadline: Instant) -> Result<bool, io::Error> {
        loop {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(false);
            }
            let timeout_ms = remaining.as_millis().clamp(1, i32::MAX as u128) as libc::c_int;
            let mut pfd = [libc::pollfd { fd, events, revents: 0 }];
            // SAFETY: `pfd` is a valid one-element mutable slice of `pollfd`.
            let rc = unsafe { libc::poll(pfd.as_mut_ptr(), 1, timeout_ms) };
            if rc < 0 {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::Interrupted {
                    continue;
                }
                return Err(err);
            }
            if rc == 0 {
                if Instant::now() >= deadline {
                    return Ok(false);
                }
                continue;
            }
            return Ok((pfd[0].revents & (events | libc::POLLHUP | libc::POLLERR)) != 0);
        }
    }

    /// Connects to a Unix stream socket without blocking past `deadline`, then
    /// switches the resulting stream to blocking mode for standard timeout I/O.
    pub(super) fn connect_before(path: &Path, deadline: Instant) -> Result<UnixStream, FrameError> {
        if Instant::now() >= deadline {
            return Err(FrameError::TimedOut);
        }
        let bytes = path.as_os_str().as_bytes();
        // SAFETY: an all-zero `sockaddr_un` is valid before setting family and path.
        let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        if bytes.is_empty() || bytes.contains(&0) || bytes.len() >= addr.sun_path.len() {
            return Err(FrameError::Io(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Unix socket path is empty, contains NUL, or is too long",
            )));
        }
        addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
        for (idx, b) in bytes.iter().enumerate() {
            addr.sun_path[idx] = *b as libc::c_char;
        }
        // SAFETY: creating an AF_UNIX non-blocking CLOEXEC socket and immediately owning its fd.
        let raw_fd = unsafe {
            libc::socket(
                libc::AF_UNIX,
                libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
                0,
            )
        };
        if raw_fd < 0 {
            return Err(FrameError::Io(io::Error::last_os_error()));
        }
        // SAFETY: `raw_fd` was just returned by `socket`.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };
        let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;
        loop {
            // SAFETY: `addr` is an initialized `sockaddr_un` of length `addr_len`.
            let rc = unsafe { libc::connect(fd.as_raw_fd(), (&raw const addr).cast::<libc::sockaddr>(), addr_len) };
            if rc == 0 {
                break;
            }
            let err = io::Error::last_os_error();
            let errno = err.raw_os_error();
            if errno == Some(libc::EINTR) {
                if Instant::now() >= deadline {
                    return Err(FrameError::TimedOut);
                }
                continue;
            }
            if errno == Some(libc::EAGAIN) {
                // On Linux, nonblocking AF_UNIX `connect` returns `EAGAIN` when
                // the listener's backlog is full without starting an async
                // connection; retry until the deadline instead of polling.
                let remaining = deadline.saturating_duration_since(Instant::now());
                if remaining.is_zero() {
                    return Err(FrameError::TimedOut);
                }
                std::thread::sleep(remaining.min(Duration::from_millis(2)));
                continue;
            }
            if errno != Some(libc::EINPROGRESS) {
                return Err(FrameError::Io(err));
            }
            if !poll_until(fd.as_raw_fd(), libc::POLLOUT, deadline).map_err(FrameError::Io)? {
                return Err(FrameError::TimedOut);
            }
            let mut so_err: libc::c_int = 0;
            let mut len = size_of::<libc::c_int>() as libc::socklen_t;
            // SAFETY: querying `SO_ERROR` on an owned socket descriptor.
            let rc = unsafe {
                libc::getsockopt(
                    fd.as_raw_fd(),
                    libc::SOL_SOCKET,
                    libc::SO_ERROR,
                    (&raw mut so_err).cast(),
                    &mut len,
                )
            };
            if rc != 0 {
                return Err(FrameError::Io(io::Error::last_os_error()));
            }
            if so_err != 0 {
                return Err(FrameError::Io(io::Error::from_raw_os_error(so_err)));
            }
            break;
        }
        let stream = UnixStream::from(fd);
        stream.set_nonblocking(false).map_err(FrameError::Io)?;
        Ok(stream)
    }

    pub(super) fn is_peer_closed(stream: &UnixStream) -> bool {
        let fd = stream.as_raw_fd();
        let mut pfd = libc::pollfd {
            fd,
            events: libc::POLLIN | libc::POLLRDHUP,
            revents: 0,
        };
        // SAFETY: `pfd` is a valid single-element `pollfd` for `stream`'s open descriptor.
        let rc = unsafe { libc::poll(&mut pfd, 1, 0) };
        if rc <= 0 {
            return false;
        }
        if (pfd.revents & (libc::POLLHUP | libc::POLLERR | libc::POLLNVAL | libc::POLLRDHUP)) != 0 {
            return true;
        }
        if (pfd.revents & libc::POLLIN) != 0 {
            let mut byte = [0u8; 1];
            // SAFETY: peeking 1 byte into a stack buffer on an open socket descriptor.
            let peeked = unsafe { libc::recv(fd, byte.as_mut_ptr().cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
            return peeked == 0;
        }
        false
    }
}

/// Writes every byte of `buf` before the monotonic `deadline`.
fn write_all_before(stream: &mut UnixStream, buf: &[u8], deadline: Instant) -> Result<(), FrameError> {
    let mut written = 0;
    while written < buf.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(FrameError::TimedOut);
        }
        stream
            .set_write_timeout(Some(remaining.max(Duration::from_micros(1))))
            .map_err(FrameError::Io)?;
        match stream.write(&buf[written..]) {
            Ok(0) => return Err(FrameError::Closed),
            Ok(n) => written += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err(FrameError::TimedOut);
            }
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    Ok(())
}

/// Fills `buf` from `stream` before the monotonic `deadline`.
fn read_exact_before(stream: &mut UnixStream, buf: &mut [u8], deadline: Instant) -> Result<(), FrameError> {
    let mut read = 0;
    while read < buf.len() {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(FrameError::TimedOut);
        }
        stream
            .set_read_timeout(Some(remaining.max(Duration::from_micros(1))))
            .map_err(FrameError::Io)?;
        match stream.read(&mut buf[read..]) {
            Ok(0) => return Err(FrameError::Closed),
            Ok(n) => read += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err(FrameError::TimedOut);
            }
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    Ok(())
}

/// Framed Unix stream client supporting both monotonic deadline I/O and
/// long-lived blocking frame exchange. Keeps an incremental [`FrameDecoder`]
/// so a read that times out partway through a frame can resume cleanly on the
/// next call without losing frame alignment.
pub struct FramedStream {
    stream: UnixStream,
    decoder: FrameDecoder,
}

impl FramedStream {
    /// Connects to `path` without blocking past `deadline`.
    pub fn connect_before(path: &Path, max_frame: usize, deadline: Instant) -> Result<Self, FrameError> {
        let stream = connect_sys::connect_before(path, deadline)?;
        Ok(Self {
            stream,
            decoder: FrameDecoder::new(max_frame),
        })
    }

    /// Wraps an already-connected blocking [`UnixStream`].
    ///
    /// The `*_before` deadline methods assume a blocking stream and rely on
    /// `SO_RCVTIMEO`/`SO_SNDTIMEO`; passing a non-blocking stream will surface
    /// `WouldBlock` as [`FrameError::TimedOut`].
    pub fn from_stream(stream: UnixStream, max_frame: usize) -> Self {
        Self {
            stream,
            decoder: FrameDecoder::new(max_frame),
        }
    }

    /// Performs the `{"version": version}` handshake within `deadline`.
    pub fn handshake_before(&mut self, version: u32, deadline: Instant) -> Result<(), FrameError> {
        self.write_frame_before(&json!({ "version": version }), deadline)?;
        let reply = self.read_frame_bytes_before(deadline)?;
        if !states_version(&reply, version) {
            return Err(FrameError::VersionMismatch { expected: version });
        }
        Ok(())
    }

    /// Encodes and writes one frame before `deadline`.
    pub fn write_frame_before<T: Serialize + ?Sized>(
        &mut self,
        message: &T,
        deadline: Instant,
    ) -> Result<(), FrameError> {
        let frame = try_encode_frame(message)?;
        write_all_before(&mut self.stream, &frame, deadline)
    }

    /// Reads one raw frame payload before `deadline`. If `deadline` expires
    /// mid-frame, already-read bytes remain buffered in `self.decoder` so a
    /// subsequent read resumes without desynchronizing the stream.
    pub fn read_frame_bytes_before(&mut self, deadline: Instant) -> Result<Vec<u8>, FrameError> {
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(body) = self.decoder.next_frame()? {
                return Ok(body);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err(FrameError::TimedOut);
            }
            self.stream
                .set_read_timeout(Some(remaining.max(Duration::from_micros(1))))
                .map_err(FrameError::Io)?;
            let want = self
                .decoder
                .bytes_needed_for_next_frame()
                .map_or(chunk.len(), |need| need.min(chunk.len()));
            match self.stream.read(&mut chunk[..want]) {
                Ok(0) => return Err(FrameError::Closed),
                Ok(n) => self.decoder.push(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                    return Err(FrameError::TimedOut);
                }
                Err(e) => return Err(FrameError::Io(e)),
            }
        }
    }

    /// Reads and deserializes one JSON frame before `deadline`.
    pub fn read_frame_before<T: DeserializeOwned>(&mut self, deadline: Instant) -> Result<T, FrameError> {
        let body = self.read_frame_bytes_before(deadline)?;
        Ok(serde_json::from_slice(&body)?)
    }

    /// Reads one frame of at most `max_bytes` straight into a [`Secret`]
    /// before `deadline`, for a frame that holds the person's password: no
    /// byte of it passes through the decoder's buffer or a chunk on the stack.
    /// Fails if bytes of a frame not yet asked for are already waiting.
    pub fn read_secret_frame_before(&mut self, max_bytes: usize, deadline: Instant) -> Result<Secret, FrameError> {
        if !self.decoder.is_empty() {
            return Err(FrameError::Io(io::Error::new(
                ErrorKind::InvalidData,
                "a frame came before it was asked for",
            )));
        }
        let mut header = [0u8; 4];
        read_exact_before(&mut self.stream, &mut header, deadline)?;
        let len = u32::from_be_bytes(header) as usize;
        if len > max_bytes {
            return Err(FrameError::TooLong { len, limit: max_bytes });
        }
        let mut body = Secret::zeroed(len);
        read_exact_before(&mut self.stream, body.as_mut_slice(), deadline)?;
        Ok(body)
    }

    /// Writes `payload`, which holds a secret, as one frame before
    /// `deadline`, with no copy of it: its length, then its bytes.
    pub fn write_secret_frame_before(&mut self, payload: &[u8], deadline: Instant) -> Result<(), FrameError> {
        let len = u32::try_from(payload.len()).map_err(|_| FrameError::TooLong {
            len: payload.len(),
            limit: u32::MAX as usize,
        })?;
        write_all_before(&mut self.stream, &len.to_be_bytes(), deadline)?;
        write_all_before(&mut self.stream, payload, deadline)
    }

    /// Encodes and writes one frame using the stream's current timeout settings.
    pub fn write_frame<T: Serialize + ?Sized>(&mut self, message: &T) -> Result<(), FrameError> {
        write_frame(&mut self.stream, message).map_err(FrameError::from)
    }

    /// Sets the read timeout on the underlying Unix stream (`None` disables
    /// read timeouts for blocking streaming reads).
    pub fn set_read_timeout(&self, timeout: Option<Duration>) -> io::Result<()> {
        self.stream.set_read_timeout(timeout)
    }

    /// Reads and deserializes one JSON frame using the stream's current timeout settings.
    pub fn read_frame<T: DeserializeOwned>(&mut self) -> Result<T, FrameError> {
        let mut chunk = [0u8; 8192];
        loop {
            if let Some(body) = self.decoder.next_frame()? {
                return Ok(serde_json::from_slice(&body)?);
            }
            let want = self
                .decoder
                .bytes_needed_for_next_frame()
                .map_or(chunk.len(), |need| need.min(chunk.len()));
            match self.stream.read(&mut chunk[..want]) {
                Ok(0) => return Err(FrameError::Closed),
                Ok(n) => self.decoder.push(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) => return Err(FrameError::from(e)),
            }
        }
    }

    /// Non-blocking check for whether the remote peer has closed or hung up
    /// the socket (for example, when Fulcrum restarts while Lever stays up).
    pub fn is_peer_closed(&self) -> bool {
        connect_sys::is_peer_closed(&self.stream)
    }

    /// Raw file descriptor of the underlying Unix socket for `poll(2)` hangup monitoring.
    pub fn raw_fd(&self) -> std::os::fd::RawFd {
        std::os::fd::AsRawFd::as_raw_fd(&self.stream)
    }

    pub fn into_inner(self) -> UnixStream {
        self.stream
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_secret_frame_goes_straight_through_and_a_frame_sent_early_is_refused() {
        let (a, b) = UnixStream::pair().unwrap();
        let mut sender = FramedStream::from_stream(a, 64);
        let mut receiver = FramedStream::from_stream(b, 64);
        let deadline = Instant::now() + Duration::from_secs(2);
        sender.write_secret_frame_before(b"test-only-pw", deadline).unwrap();
        let got = receiver.read_secret_frame_before(64, deadline).unwrap();
        assert_eq!(got.as_bytes(), b"test-only-pw");
        assert_eq!(got.capacity(), got.len(), "read into exactly its own room");

        sender.write_secret_frame_before(b"0123456789", deadline).unwrap();
        assert!(matches!(
            receiver.read_secret_frame_before(4, deadline),
            Err(FrameError::TooLong { len: 10, limit: 4 })
        ));

        // Bytes of a frame not asked for, already buffered, on a stream
        // that is otherwise fine: refused as such, and nothing is read.
        let (a, b) = UnixStream::pair().unwrap();
        let mut early_sender = FramedStream::from_stream(a, 64);
        let mut early = FramedStream::from_stream(b, 64);
        early.decoder.push(&[0, 0]);
        early_sender.write_secret_frame_before(b"later", deadline).unwrap();
        assert!(matches!(
            early.read_secret_frame_before(64, deadline),
            Err(FrameError::Io(e)) if e.kind() == ErrorKind::InvalidData
        ));
        drop(sender);
        let (a, b) = UnixStream::pair().unwrap();
        let mut receiver = FramedStream::from_stream(b, 64);
        drop(a);
        assert!(matches!(
            receiver.read_secret_frame_before(64, deadline),
            Err(FrameError::Closed)
        ));
    }
    use std::os::unix::net::UnixListener;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

    fn temp_sock(label: &str) -> PathBuf {
        static SEQ: AtomicUsize = AtomicUsize::new(0);
        let id = SEQ.fetch_add(1, Ordering::Relaxed);
        PathBuf::from("/tmp").join(format!("crowbar-ipc-frames-{}-{label}-{id}.sock", std::process::id()))
    }

    #[test]
    fn decoder_reassembles_byte_by_byte_and_enforces_limit_immediately() {
        let mut dec = FrameDecoder::new(64);
        let f1 = encode_frame(&json!({ "reply": "ok" }));
        let f2 = encode_frame(&json!({ "event": "done" }));
        let combined = [f1, f2].concat();
        let mut out = Vec::new();
        for b in &combined {
            dec.push(&[*b]);
            while let Some(frame) = dec.next_frame().unwrap() {
                out.push(serde_json::from_slice::<Value>(&frame).unwrap());
            }
        }
        assert_eq!(out, [json!({ "reply": "ok" }), json!({ "event": "done" })]);
        assert!(dec.is_empty());

        // Oversized header is rejected as soon as 4 bytes arrive.
        let mut dec = FrameDecoder::new(32);
        dec.push(&100u32.to_be_bytes());
        assert_eq!(dec.next_frame(), Err(FrameTooLong { len: 100, limit: 32 }));
    }

    #[test]
    fn states_version_accepts_only_exact_single_field_object() {
        assert!(states_version(br#"{"version":1}"#, 1));
        assert!(!states_version(br#"{"version":2}"#, 1));
        assert!(!states_version(br#"{"version":1,"extra":true}"#, 1));
        assert!(!states_version(br#"not json"#, 1));
    }

    #[test]
    fn framed_stream_handshake_and_exchange() {
        let path = temp_sock("handshake");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let hello = read_frame_bytes(&mut peer, 1024).unwrap();
            assert!(states_version(&hello, VERSION_1));
            write_frame(&mut peer, &json!({ "version": VERSION_1 })).unwrap();
            let req: Value = read_frame(&mut peer, 1024).unwrap();
            assert_eq!(req, json!({ "op": "status" }));
            write_frame(&mut peer, &json!({ "reply": "ok" })).unwrap();
        });

        let deadline = Instant::now() + Duration::from_secs(2);
        let mut client = FramedStream::connect_before(&path, 4096, deadline).unwrap();
        client.handshake_before(VERSION_1, deadline).unwrap();
        client.write_frame_before(&json!({ "op": "status" }), deadline).unwrap();
        let reply: Value = client.read_frame_before(deadline).unwrap();
        assert_eq!(reply, json!({ "reply": "ok" }));

        server.join().unwrap();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn framed_stream_enforces_monotonic_deadline_on_drip_replies() {
        let path = temp_sock("drip");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        let server = std::thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let frame = encode_frame(&json!({ "version": VERSION_1 }));
            for b in &frame {
                if peer.write_all(&[*b]).is_err() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(25));
            }
        });

        let started = Instant::now();
        let deadline = started + Duration::from_millis(90);
        let mut client = FramedStream::connect_before(&path, 4096, deadline).unwrap();
        let err = client.handshake_before(VERSION_1, deadline).unwrap_err();
        assert!(matches!(err, FrameError::TimedOut), "{err:?}");
        assert!(
            started.elapsed() < Duration::from_millis(240),
            "drip reply overran deadline: {:?}",
            started.elapsed()
        );
        let _ = server.join();
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn connect_before_rejects_embedded_and_leading_nul_bytes() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;

        let deadline = Instant::now() + Duration::from_secs(1);
        for raw in [b"\0abstract".as_slice(), b"/tmp/crowbar\0nul.sock".as_slice()] {
            let path = Path::new(OsStr::from_bytes(raw));
            let err = FramedStream::connect_before(path, 1024, deadline)
                .err()
                .expect("NUL path must fail");
            assert!(
                matches!(err, FrameError::Io(ref e) if e.kind() == ErrorKind::InvalidInput),
                "expected InvalidInput for {raw:?}, got {err:?}"
            );
        }
    }

    #[test]
    #[allow(unsafe_code)]
    fn connect_before_times_out_when_listener_backlog_is_full() {
        use std::os::fd::AsRawFd;

        let path = temp_sock("backlog");
        let _ = std::fs::remove_file(&path);
        let listener = UnixListener::bind(&path).unwrap();
        // Clamp the listen backlog to 1 so a handful of unaccepted clients fill it.
        // SAFETY: `listener` owns a valid listening socket fd.
        let rc = unsafe { libc::listen(listener.as_raw_fd(), 1) };
        assert_eq!(rc, 0);

        let mut held = Vec::new();
        let mut hit_full = false;
        for _ in 0..32 {
            let deadline = Instant::now() + Duration::from_millis(30);
            match FramedStream::connect_before(&path, 1024, deadline) {
                Ok(stream) => held.push(stream),
                Err(FrameError::TimedOut) => {
                    hit_full = true;
                    break;
                }
                Err(other) => panic!("expected TimedOut on full backlog, got {other:?}"),
            }
        }
        assert!(hit_full, "expected connect_before to time out once backlog filled");
        drop(held);
        drop(listener);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn would_block_maps_to_timed_out() {
        let err = FrameError::from(io::Error::new(ErrorKind::WouldBlock, "timeout"));
        assert!(matches!(err, FrameError::TimedOut));
    }

    #[test]
    fn framed_stream_preserves_partial_frame_across_timeout() {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let mut client = FramedStream::from_stream(reader, 1024);
        let frame = encode_frame(&json!({ "reply": "late", "ok": true }));
        let split = 7;

        let sender = std::thread::spawn(move || {
            writer.write_all(&frame[..split]).unwrap();
            std::thread::sleep(Duration::from_millis(80));
            writer.write_all(&frame[split..]).unwrap();
            write_frame(&mut writer, &json!({ "reply": "next", "n": 2 })).unwrap();
        });

        let first = client.read_frame_before::<Value>(Instant::now() + Duration::from_millis(30));
        assert!(
            matches!(first, Err(FrameError::TimedOut)),
            "expected mid-frame timeout: {first:?}"
        );

        let resumed: Value = client
            .read_frame_before(Instant::now() + Duration::from_secs(2))
            .expect("mid-frame timeout must preserve already-read bytes");
        assert_eq!(resumed, json!({ "reply": "late", "ok": true }));

        let second: Value = client
            .read_frame_before(Instant::now() + Duration::from_secs(2))
            .expect("subsequent frame stays aligned");
        assert_eq!(second, json!({ "reply": "next", "n": 2 }));
        sender.join().unwrap();
    }

    #[test]
    fn framed_stream_blocking_read_frame_preserves_partial_frame_across_timeout() {
        let (mut writer, reader) = UnixStream::pair().unwrap();
        reader.set_read_timeout(Some(Duration::from_millis(30))).unwrap();
        let mut client = FramedStream::from_stream(reader, 1024);
        let frame = encode_frame(&json!({ "reply": "blocking", "ok": true }));
        let split = 7;

        let sender = std::thread::spawn(move || {
            writer.write_all(&frame[..split]).unwrap();
            std::thread::sleep(Duration::from_millis(80));
            writer.write_all(&frame[split..]).unwrap();
        });

        let first = client.read_frame::<Value>();
        assert!(
            matches!(first, Err(FrameError::TimedOut)),
            "expected timeout: {first:?}"
        );

        client.stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let resumed: Value = client
            .read_frame()
            .expect("blocking read_frame must preserve partial bytes across SO_RCVTIMEO timeout");
        assert_eq!(resumed, json!({ "reply": "blocking", "ok": true }));
        sender.join().unwrap();
    }

    #[test]
    fn framed_stream_detects_peer_close_without_blocking() {
        let (writer, reader) = UnixStream::pair().unwrap();
        let client = FramedStream::from_stream(reader, 1024);
        assert!(!client.is_peer_closed());
        drop(writer);
        assert!(client.is_peer_closed());
    }
}
