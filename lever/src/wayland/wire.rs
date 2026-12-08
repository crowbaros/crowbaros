//! Minimal synchronous Wayland wire client wrapper over `fulcrum-wire`.

use fulcrum_wire::{
    ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, Incoming, NewId,
    protocol::wayland::{wl_display, wl_registry},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    collections::VecDeque,
    os::{
        fd::{AsRawFd, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
    path::Path,
    time::{Duration, Instant},
};

pub(crate) const DISPLAY_ID: u32 = 1;

#[derive(Debug, Clone)]
pub(super) struct Global {
    pub(crate) name: u32,
    pub(crate) interface: String,
    pub(crate) version: u32,
}

#[derive(Debug)]
pub(crate) enum WireError {
    Connection(ConnectionError),
    Protocol { object_id: u32, code: u32, message: String },
    Timeout(&'static str),
    MessageTooLong,
    MissingGlobal(&'static str),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Connection(err) => write!(f, "{err}"),
            Self::Protocol {
                object_id,
                code,
                message,
            } => write!(
                f,
                "Wayland protocol error on object {object_id} (code {code}): {message}"
            ),
            Self::Timeout(stage) => write!(f, "timed out waiting for Fulcrum Wayland {stage}"),
            Self::MessageTooLong => write!(
                f,
                "Input request exceeds Fulcrum's 4096-byte wire message limit; split longer text into smaller chunks."
            ),
            Self::MissingGlobal(iface) => write!(f, "Fulcrum Wayland socket did not offer {iface}"),
        }
    }
}

impl From<ConnectionError> for WireError {
    fn from(err: ConnectionError) -> Self {
        Self::Connection(err)
    }
}

/// Low-level `fulcrum-wire` client connection with explicit deadlines.
pub(crate) struct RawWayland {
    conn: Connection,
    next_id: u32,
    pub(super) registry_id: u32,
    pub(super) globals: Vec<Global>,
}

#[expect(unsafe_code, reason = "non-blocking AF_UNIX SOCK_NONBLOCK connect uses libc")]
fn connect_unix_nonblocking(path: &Path) -> std::io::Result<UnixStream> {
    use std::os::fd::FromRawFd;
    use std::os::unix::ffi::OsStrExt;
    let bytes = path.as_os_str().as_bytes();
    // SAFETY: `sockaddr_un` is a POD C struct.
    let mut addr: libc::sockaddr_un = unsafe { std::mem::zeroed() };
    addr.sun_family = libc::AF_UNIX as libc::sa_family_t;
    if bytes.is_empty() || bytes.len() >= addr.sun_path.len() || bytes.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid unix socket path",
        ));
    }
    for (dst, &src) in addr.sun_path.iter_mut().zip(bytes.iter()) {
        *dst = src as libc::c_char;
    }
    // SAFETY: creating a nonblocking CLOEXEC AF_UNIX stream socket.
    let fd = unsafe {
        libc::socket(
            libc::AF_UNIX,
            libc::SOCK_STREAM | libc::SOCK_NONBLOCK | libc::SOCK_CLOEXEC,
            0,
        )
    };
    if fd < 0 {
        return Err(std::io::Error::last_os_error());
    }
    let addr_len = (std::mem::offset_of!(libc::sockaddr_un, sun_path) + bytes.len() + 1) as libc::socklen_t;
    // SAFETY: `fd` is a valid AF_UNIX socket and `addr` is initialized for `addr_len` bytes.
    let rc = unsafe { libc::connect(fd, std::ptr::from_ref(&addr).cast(), addr_len) };
    if rc < 0 {
        let err = std::io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINPROGRESS) {
            // SAFETY: `fd` is owned here and not yet wrapped in `UnixStream`.
            unsafe { libc::close(fd) };
            return Err(err);
        }
    }
    // SAFETY: `fd` is a valid socket owned exclusively here.
    Ok(unsafe { UnixStream::from_raw_fd(fd) })
}

impl RawWayland {
    pub(crate) fn connect(path: &Path, deadline: Instant) -> Result<Self, WireError> {
        let stream = UnixStream::connect(path).map_err(|e| WireError::Connection(ConnectionError::Io(e)))?;
        Self::from_stream(stream, deadline)
    }

    /// Connects to a Wayland Unix socket using `SOCK_NONBLOCK`, returning
    /// `WireError::Connection(ConnectionError::Io(WouldBlock))` immediately if
    /// the peer's accept queue is full rather than blocking the caller's loop.
    pub(crate) fn connect_nonblocking(path: &Path, deadline: Instant) -> Result<Self, WireError> {
        let stream = connect_unix_nonblocking(path).map_err(|e| WireError::Connection(ConnectionError::Io(e)))?;
        Self::from_stream(stream, deadline)
    }

    fn from_stream(stream: UnixStream, deadline: Instant) -> Result<Self, WireError> {
        let conn = Connection::new(stream).map_err(|e| WireError::Connection(ConnectionError::Io(e)))?;
        let mut raw = Self {
            conn,
            next_id: 2,
            registry_id: 0,
            globals: Vec::new(),
        };
        let registry_id = raw.alloc_id();
        raw.registry_id = registry_id;
        raw.send(
            DISPLAY_ID,
            wl_display::Request::GetRegistry {
                registry: NewId(registry_id),
            },
            deadline,
        )?;
        Ok(raw)
    }

    pub(crate) fn raw_fd(&self) -> RawFd {
        self.conn.stream().as_raw_fd()
    }

    pub(crate) fn is_peer_closed(&self) -> bool {
        let mut fds = [PollFd::new(
            self.conn.stream(),
            PollFlags::RDHUP | PollFlags::HUP | PollFlags::ERR,
        )];
        let zero = Timespec { tv_sec: 0, tv_nsec: 0 };
        match poll(&mut fds, Some(&zero)) {
            Ok(_) => fds[0]
                .revents()
                .intersects(PollFlags::RDHUP | PollFlags::HUP | PollFlags::ERR),
            Err(_) => true,
        }
    }

    pub(crate) fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(2);
        id
    }

    pub(crate) fn send(&mut self, object_id: u32, message: impl Encode, deadline: Instant) -> Result<(), WireError> {
        let mut writer = ArgWriter::default();
        let opcode = message.opcode();
        message.encode(&mut writer);
        let (bytes, fds) = writer
            .finish(object_id, opcode)
            .map_err(|_| WireError::MessageTooLong)?;
        self.conn.queue(bytes, fds)?;
        self.flush_until(deadline)
    }

    fn flush_until(&mut self, deadline: Instant) -> Result<(), WireError> {
        while !self.conn.flush()? {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireError::Timeout("flush"));
            }
            let wait = (deadline - now).min(Duration::from_millis(50));
            let mut fds = [PollFd::new(self.conn.stream(), PollFlags::OUT)];
            let ts = Timespec {
                tv_sec: wait.as_secs() as i64,
                tv_nsec: wait.subsec_nanos() as i64,
            };
            let _ = poll(&mut fds, Some(&ts));
        }
        Ok(())
    }

    pub(crate) fn next_event(&mut self, deadline: Instant) -> Result<Option<Incoming>, WireError> {
        loop {
            if let Some(msg) = self.conn.next_message().map_err(ConnectionError::Decode)? {
                if msg.header.object == DISPLAY_ID {
                    let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                    if let Ok(event) = wl_display::Event::decode(msg.header.opcode, &mut reader) {
                        match event {
                            wl_display::Event::Error {
                                object_id,
                                code,
                                message,
                            } => {
                                return Err(WireError::Protocol {
                                    object_id: object_id.0,
                                    code,
                                    message,
                                });
                            }
                            wl_display::Event::DeleteId { .. } => continue,
                        }
                    }
                }
                if msg.header.object == self.registry_id {
                    let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                    if let Ok(event) = wl_registry::Event::decode(msg.header.opcode, &mut reader) {
                        match event {
                            wl_registry::Event::Global {
                                name,
                                interface,
                                version,
                            } => {
                                self.globals.push(Global {
                                    name,
                                    interface,
                                    version,
                                });
                            }
                            wl_registry::Event::GlobalRemove { name } => {
                                self.globals.retain(|g| g.name != name);
                            }
                        }
                        continue;
                    }
                }
                return Ok(Some(msg));
            }
            if self.conn.fill()? > 0 {
                continue;
            }
            let now = Instant::now();
            if now >= deadline {
                return Ok(None);
            }
            let wait = (deadline - now).min(Duration::from_millis(25));
            let mut fds = [PollFd::new(self.conn.stream(), PollFlags::IN)];
            let ts = Timespec {
                tv_sec: wait.as_secs() as i64,
                tv_nsec: wait.subsec_nanos() as i64,
            };
            let _ = poll(&mut fds, Some(&ts));
        }
    }

    pub(crate) fn drain_available(&mut self) -> Result<Vec<Incoming>, WireError> {
        let mut out = Vec::new();
        loop {
            while let Some(msg) = self.conn.next_message().map_err(ConnectionError::Decode)? {
                if msg.header.object == DISPLAY_ID {
                    let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                    if let Ok(event) = wl_display::Event::decode(msg.header.opcode, &mut reader) {
                        match event {
                            wl_display::Event::Error {
                                object_id,
                                code,
                                message,
                            } => {
                                return Err(WireError::Protocol {
                                    object_id: object_id.0,
                                    code,
                                    message,
                                });
                            }
                            wl_display::Event::DeleteId { .. } => continue,
                        }
                    }
                }
                if msg.header.object == self.registry_id {
                    let mut reader = ArgReader::new(&msg.body, self.conn.fds());
                    if let Ok(event) = wl_registry::Event::decode(msg.header.opcode, &mut reader) {
                        match event {
                            wl_registry::Event::Global {
                                name,
                                interface,
                                version,
                            } => self.globals.push(Global {
                                name,
                                interface,
                                version,
                            }),
                            wl_registry::Event::GlobalRemove { name } => self.globals.retain(|g| g.name != name),
                        }
                        continue;
                    }
                }
                out.push(msg);
            }
            if self.conn.fill()? == 0 {
                break;
            }
        }
        Ok(out)
    }

    pub(crate) fn bind_global(
        &mut self,
        interface: &'static str,
        max_version: u32,
        deadline: Instant,
    ) -> Result<u32, WireError> {
        let global = self
            .globals
            .iter()
            .find(|g| g.interface == interface)
            .cloned()
            .ok_or(WireError::MissingGlobal(interface))?;
        let id = self.alloc_id();
        let version = global.version.min(max_version);
        self.send(
            self.registry_id,
            wl_registry::Request::Bind {
                name: global.name,
                id: DynamicNewId {
                    interface: global.interface,
                    version,
                    id,
                },
            },
            deadline,
        )?;
        Ok(id)
    }

    pub(crate) fn fds(&mut self) -> &mut VecDeque<OwnedFd> {
        self.conn.fds()
    }
}
