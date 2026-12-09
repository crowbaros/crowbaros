// SPDX-License-Identifier: MIT

use super::codec::{FrameDecoder, FrameError, states_version, try_encode_frame, version_frame, write_frame};
use crate::secret::Secret;
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

#[expect(
    unsafe_code,
    reason = "non-blocking AF_UNIX connect and POLLRDHUP peek require libc socket calls"
)]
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
                // Linux AF_UNIX nonblocking connect returns EAGAIN (not EINPROGRESS) on a full backlog; retry until deadline.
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
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) if matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock) => {
                return Err(FrameError::TimedOut);
            }
            Err(e) => return Err(FrameError::Io(e)),
        }
    }
    Ok(())
}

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
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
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
    pub(super) stream: UnixStream,
    pub(super) decoder: FrameDecoder,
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
        self.write_version_before(version, deadline)?;
        let reply = self.read_frame_bytes_before(deadline)?;
        if !states_version(&reply, version) {
            return Err(FrameError::VersionMismatch { expected: version });
        }
        Ok(())
    }

    /// Writes the frame that states `version` before `deadline`, as the end
    /// that answers a handshake does once it has read the peer's.
    pub fn write_version_before(&mut self, version: u32, deadline: Instant) -> Result<(), FrameError> {
        write_all_before(&mut self.stream, &version_frame(version), deadline)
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
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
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
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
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
    pub fn raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }

    pub fn into_inner(self) -> UnixStream {
        self.stream
    }
}

impl AsFd for FramedStream {
    fn as_fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }
}

impl AsRawFd for FramedStream {
    fn as_raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }
}
