// SPDX-License-Identifier: MIT

use crate::secret::{Secret, wipe};
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use std::fmt;
use std::io::{self, ErrorKind, Read, Write};

/// Protocol version 1 used on Fulcrum's and Lever's framed Unix sockets.
pub const VERSION_1: u32 = 1;

/// Standard frame size limit (4 MiB).
pub const DEFAULT_MAX_FRAME: usize = 4 * 1024 * 1024;

/// Large frame size limit (64 MiB), used by clients that resume long threads.
pub const LARGE_MAX_FRAME: usize = 64 * 1024 * 1024;

/// The first byte of a frame that holds one part of a longer message. The
/// parts of a message follow one another, each a frame that starts with this
/// byte, and the frame after the last of them, which does not, ends it: the
/// message is the bytes of each part after this one, then that frame's. A
/// part holds at least one byte more; a frame of this byte alone is no part.
/// No JSON text holds this byte, so a frame of JSON is never taken for a part.
pub const PART_MARK: u8 = 0x1e;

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
#[expect(
    clippy::expect_used,
    reason = "infallible public signature retained for external IPC callers"
)]
pub fn encode_frame<T: Serialize + ?Sized>(message: &T) -> Vec<u8> {
    try_encode_frame(message).expect("frame JSON serialization failed")
}

/// Serializes `message` as JSON in frames no longer than `frame_limit` bytes:
/// one frame when it fits, and otherwise parts that [`FrameDecoder`] and
/// [`read_frame_bytes`] join, as [`PART_MARK`] says.
pub fn try_encode_frame_parts<T: Serialize + ?Sized>(message: &T, frame_limit: usize) -> Result<Vec<u8>, FrameError> {
    let body = serde_json::to_vec(message)?;
    let frame_limit = frame_limit.max(2);
    let part_len = frame_limit - 1;
    if body.len() <= frame_limit {
        return encode_bytes(&body);
    }
    let mut out = Vec::with_capacity(body.len() + 5 * (body.len() / part_len + 1));
    let mut rest = body.as_slice();
    while rest.len() > frame_limit {
        let (part, after) = rest.split_at(part_len);
        let len = u32::try_from(part.len() + 1).map_err(|_| FrameError::TooLong {
            len: part.len() + 1,
            limit: u32::MAX as usize,
        })?;
        out.extend_from_slice(&len.to_be_bytes());
        out.push(PART_MARK);
        out.extend_from_slice(part);
        rest = after;
    }
    out.extend_from_slice(&encode_bytes(rest)?);
    Ok(out)
}

/// Writes one JSON message as one length-prefixed frame.
pub fn write_frame<T: Serialize + ?Sized>(stream: &mut impl Write, message: &T) -> io::Result<()> {
    let bytes = try_encode_frame(message).map_err(io::Error::from)?;
    stream.write_all(&bytes)
}

/// Writes a single JSON frame from a bounded buffer wiped even on a short write.
pub fn write_private_frame<T: Serialize + ?Sized>(
    stream: &mut impl Write,
    message: &T,
    max_bytes: usize,
) -> io::Result<()> {
    let mut frame = Secret::zeroed(max_bytes);
    let mut output = io::Cursor::new(frame.as_mut_slice());
    serde_json::to_writer(&mut output, message)?;
    let len = u32::try_from(output.position()).map_err(|_| io::ErrorKind::InvalidInput)?;
    stream.write_all(&len.to_be_bytes())?;
    stream.write_all(&frame.as_bytes()[..len as usize])
}

/// Reads one length-prefixed frame payload, joining the parts of a longer
/// message, and rejects a message longer than `max_bytes` before allocating
/// for it.
pub fn read_frame_bytes(stream: &mut impl Read, max_bytes: usize) -> Result<Vec<u8>, FrameError> {
    let mut joined = Vec::new();
    loop {
        let mut header = [0u8; 4];
        stream.read_exact(&mut header)?;
        let len = u32::from_be_bytes(header) as usize;
        let total = joined.len().saturating_add(len);
        if total > max_bytes {
            return Err(FrameError::TooLong {
                len: total,
                limit: max_bytes,
            });
        }
        if len < 2 {
            let start = joined.len();
            joined.resize(total, 0);
            stream.read_exact(&mut joined[start..])?;
            return Ok(joined);
        }
        let mut first = [0u8; 1];
        stream.read_exact(&mut first)?;
        let part = first[0] == PART_MARK;
        if !part {
            joined.push(first[0]);
        }
        let start = joined.len();
        joined.resize(start + len - 1, 0);
        stream.read_exact(&mut joined[start..])?;
        if !part {
            return Ok(joined);
        }
    }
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

/// The frame that states `version` and nothing else, which each end of a
/// channel writes first: the JSON object `{"version": version}` behind its
/// length. [`states_version`] reads its payload back.
pub fn version_frame(version: u32) -> Vec<u8> {
    encode_frame(&json!({ "version": version }))
}

/// Performs the blocking version handshake: sends `{"version": version}`, reads
/// the peer's handshake frame (bounded by `max_bytes`), and verifies an exact
/// match.
pub fn state_version(stream: &mut (impl Read + Write), version: u32, max_bytes: usize) -> Result<(), FrameError> {
    stream.write_all(&version_frame(version)).map_err(FrameError::from)?;
    let body = read_frame_bytes(stream, max_bytes)?;
    if !states_version(&body, version) {
        return Err(FrameError::VersionMismatch { expected: version });
    }
    Ok(())
}

/// Incremental frame decoder that checks advertised frame lengths before
/// buffering an oversized payload.
pub struct FrameDecoder {
    limit: usize,
    private: bool,
    waiting: Vec<u8>,
    joined: Vec<u8>,
}

impl fmt::Debug for FrameDecoder {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("FrameDecoder")
            .field("limit", &self.limit)
            .field("pending", &self.pending_len())
            .finish()
    }
}

impl Drop for FrameDecoder {
    fn drop(&mut self) {
        if self.private {
            wipe(&mut self.waiting);
            wipe(&mut self.joined);
        }
    }
}

fn append(buffer: &mut Vec<u8>, bytes: &[u8], private: bool) {
    let needed = buffer.len() + bytes.len();
    if private && needed > buffer.capacity() {
        let mut grown = Vec::with_capacity(needed.max(buffer.capacity().saturating_mul(2)));
        grown.extend_from_slice(buffer);
        wipe(buffer);
        *buffer = grown;
    }
    buffer.extend_from_slice(bytes);
}

impl FrameDecoder {
    pub fn new(limit: usize) -> Self {
        Self {
            limit,
            private: false,
            waiting: Vec::new(),
            joined: Vec::new(),
        }
    }

    /// Wipes buffered input on consumption, growth and drop. The caller owns
    /// and must wipe the returned frames and the original read buffer.
    pub fn new_private(limit: usize) -> Self {
        let mut decoder = Self::new(limit);
        decoder.private = true;
        decoder
    }

    pub fn push(&mut self, bytes: &[u8]) {
        append(&mut self.waiting, bytes, self.private);
    }

    fn consume(&mut self, count: usize) {
        let remaining = self.waiting.len() - count;
        self.waiting.copy_within(count.., 0);
        if self.private {
            wipe(&mut self.waiting[remaining..]);
        }
        self.waiting.truncate(remaining);
    }

    pub fn pending_len(&self) -> usize {
        self.waiting.len() + self.joined.len()
    }

    pub fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.joined.is_empty()
    }

    pub(super) fn bytes_needed_for_next_frame(&self) -> Option<usize> {
        if self.waiting.len() < 4 {
            return Some(4 - self.waiting.len());
        }
        let header = self.waiting.first_chunk::<4>()?;
        let len = u32::from_be_bytes(*header) as usize;
        if self.joined.len().saturating_add(len) > self.limit {
            return None;
        }
        (4 + len).checked_sub(self.waiting.len()).filter(|n| *n > 0)
    }

    /// Returns the next complete message, with the parts of a longer one
    /// joined, `Ok(None)` if more bytes are needed, or `Err(FrameTooLong)` as
    /// soon as a 4-byte header takes the message past `self.limit`.
    pub fn next_frame(&mut self) -> Result<Option<Vec<u8>>, FrameTooLong> {
        loop {
            let Some(header) = self.waiting.first_chunk::<4>() else {
                return Ok(None);
            };
            let len = u32::from_be_bytes(*header) as usize;
            let total = self.joined.len().saturating_add(len);
            if total > self.limit {
                return Err(FrameTooLong {
                    len: total,
                    limit: self.limit,
                });
            }
            if self.waiting.len() < 4 + len {
                return Ok(None);
            }
            let payload = &self.waiting[4..4 + len];
            if len > 1 && payload.first() == Some(&PART_MARK) {
                append(&mut self.joined, &payload[1..], self.private);
                self.consume(4 + len);
                continue;
            }
            let message = if self.joined.is_empty() {
                payload.to_vec()
            } else {
                let mut joined = std::mem::take(&mut self.joined);
                append(&mut joined, payload, self.private);
                joined
            };
            self.consume(4 + len);
            return Ok(Some(message));
        }
    }
}
