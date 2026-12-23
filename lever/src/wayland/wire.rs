//! Minimal synchronous Wayland wire client wrapper over `fulcrum-wire`.

use fulcrum_wire::{
    ConnectionError, Encode, Incoming,
    client::{self, Connect, Received, SendError, Session},
};
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use std::{
    collections::VecDeque,
    os::{
        fd::{AsRawFd, OwnedFd, RawFd},
        unix::{ffi::OsStrExt, net::UnixStream},
    },
    path::Path,
    time::{Duration, Instant},
};

pub(crate) use fulcrum_wire::client::DISPLAY_ID;
pub(super) use fulcrum_wire::client::Global;

const FLUSH_SLICE: Duration = Duration::from_millis(50);
const READ_SLICE: Duration = Duration::from_millis(25);
const SUN_PATH_LEN: usize = size_of::<libc::sockaddr_un>() - std::mem::offset_of!(libc::sockaddr_un, sun_path);

#[derive(Debug)]
pub(crate) enum WireError {
    Connection(ConnectionError),
    Protocol { object_id: u32, code: u32, message: String },
    Timeout(&'static str),
    MessageTooLong,
    MissingGlobal(&'static str),
}

impl WireError {
    pub(crate) fn says_no_one_listens(&self) -> bool {
        use std::io::ErrorKind::{ConnectionRefused, NotFound};
        matches!(self, Self::Connection(ConnectionError::Io(e)) if matches!(e.kind(), ConnectionRefused | NotFound))
    }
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

fn unsent(error: SendError) -> WireError {
    match error {
        SendError::TooLong(_) => WireError::MessageTooLong,
        SendError::Connection(error) => WireError::Connection(error),
    }
}

/// Low-level `fulcrum-wire` client connection with explicit deadlines.
pub(crate) struct RawWayland {
    session: Session,
}

fn connect_unix_nonblocking(path: &Path) -> std::io::Result<UnixStream> {
    let bytes = path.as_os_str().as_bytes();
    if bytes.is_empty() || bytes.len() >= SUN_PATH_LEN || bytes.contains(&0) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "invalid unix socket path",
        ));
    }
    client::connect(path, Connect::NonBlocking)
}

impl RawWayland {
    pub(crate) fn connect(path: &Path, deadline: Instant) -> Result<Self, WireError> {
        let stream =
            client::connect(path, Connect::Blocking).map_err(|e| WireError::Connection(ConnectionError::Io(e)))?;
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
        let session = Session::new(stream).map_err(|e| WireError::Connection(ConnectionError::Io(e)))?;
        let mut raw = Self { session };
        raw.session.get_registry().map_err(unsent)?;
        raw.flush_until(deadline)?;
        Ok(raw)
    }

    pub(crate) fn raw_fd(&self) -> RawFd {
        self.session.stream().as_raw_fd()
    }

    pub(crate) fn is_peer_closed(&self) -> bool {
        let mut fds = [PollFd::new(
            self.session.stream(),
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
        self.session.alloc_id()
    }

    pub(super) fn registry_id(&self) -> u32 {
        self.session.registry()
    }

    pub(super) fn globals(&self) -> &[Global] {
        self.session.globals()
    }

    pub(crate) fn send(&mut self, object_id: u32, message: impl Encode, deadline: Instant) -> Result<(), WireError> {
        self.session.queue(object_id, message).map_err(unsent)?;
        self.flush_until(deadline)
    }

    pub(super) fn send_now(&mut self, object_id: u32, message: impl Encode) -> Result<(), WireError> {
        self.session.queue(object_id, message).map_err(unsent)?;
        self.flush()
    }

    pub(super) fn wants_write(&mut self) -> bool {
        self.session.connection().waiting() != 0
    }

    pub(super) fn flush(&mut self) -> Result<(), WireError> {
        self.session.flush()?;
        Ok(())
    }

    pub(super) fn flush_until(&mut self, deadline: Instant) -> Result<(), WireError> {
        if self.session.flush_before(deadline, FLUSH_SLICE)? {
            Ok(())
        } else {
            Err(WireError::Timeout("flush"))
        }
    }

    fn sorted(&mut self, msg: Incoming) -> Result<Option<Incoming>, WireError> {
        match self.session.sort(msg) {
            Received::Error(error) => Err(WireError::Protocol {
                object_id: error.object,
                code: error.code,
                message: error.message,
            }),
            Received::Handled => Ok(None),
            Received::Unreadable(msg, _) | Received::Event(msg) => Ok(Some(msg)),
        }
    }

    pub(crate) fn next_event(&mut self, deadline: Instant) -> Result<Option<Incoming>, WireError> {
        loop {
            let Some(msg) = self.session.next_before(deadline, READ_SLICE)? else {
                return Ok(None);
            };
            if let Some(msg) = self.sorted(msg)? {
                return Ok(Some(msg));
            }
        }
    }

    pub(crate) fn drain_available(&mut self) -> Result<Vec<Incoming>, WireError> {
        let mut out = Vec::new();
        while let Some(msg) = self.session.next_ready()? {
            if let Some(msg) = self.sorted(msg)? {
                out.push(msg);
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
            .session
            .global(interface)
            .ok_or(WireError::MissingGlobal(interface))?;
        let (name, version) = (global.name, global.version.min(max_version));
        let id = self.session.bind(name, interface, version).map_err(unsent)?;
        self.flush_until(deadline)?;
        Ok(id)
    }

    pub(crate) fn fds(&mut self) -> &mut VecDeque<OwnedFd> {
        self.session.fds()
    }
}
