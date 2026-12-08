//! The client's end of a Wayland session: connecting, the ids of the objects
//! this end makes, the registry and its globals, what the display says of
//! errors and deleted ids, and writing and reading before a deadline.
//!
//! Every client of Fulcrum's wire takes these steps. What differs between
//! clients stays theirs: how long each waits, whether it blocks, and how it
//! words what went wrong.

use std::{
    collections::{HashMap, VecDeque},
    fmt, io,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::Path,
    time::{Duration, Instant},
};

use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType, sockopt},
};

use crate::{
    codec::{ArgReader, DecodeError, DynamicNewId, Encode, NewId, TooLong},
    protocol::wayland::{wl_callback, wl_display, wl_registry},
    socket::{Connection, ConnectionError, Incoming},
};

/// The id of `wl_display`, the one object every connection starts with.
pub const DISPLAY_ID: u32 = 1;

/// How connecting waits when the compositor's queue of new connections is
/// full. Nothing else makes connecting to a Unix socket wait.
#[derive(Clone, Copy, Debug)]
pub enum Connect {
    /// For as long as it takes.
    Blocking,
    /// Until this moment, and for a millisecond at the least. Then it fails
    /// with [`io::ErrorKind::WouldBlock`].
    Before(Instant),
    /// Not at all: a full queue fails with [`io::ErrorKind::WouldBlock`] at
    /// once, and the stream that comes back does not block either.
    NonBlocking,
}

/// Connects to the socket at `path`.
pub fn connect(path: &Path, wait: Connect) -> io::Result<UnixStream> {
    let flags = match wait {
        Connect::Blocking => return UnixStream::connect(path),
        Connect::Before(_) => SocketFlags::CLOEXEC,
        Connect::NonBlocking => SocketFlags::CLOEXEC | SocketFlags::NONBLOCK,
    };
    let socket = rustix::net::socket_with(AddressFamily::UNIX, SocketType::STREAM, flags, None)?;
    if let Connect::Before(deadline) = wait {
        let left = deadline
            .saturating_duration_since(Instant::now())
            .max(Duration::from_millis(1));
        sockopt::set_socket_timeout(&socket, sockopt::Timeout::Send, Some(left))?;
    }
    let address = SocketAddrUnix::new(path)?;
    match rustix::net::connect(&socket, &address) {
        Ok(()) => {}
        Err(rustix::io::Errno::INPROGRESS) if matches!(wait, Connect::NonBlocking) => {}
        Err(errno) => return Err(errno.into()),
    }
    Ok(UnixStream::from(socket))
}

/// A global as the registry advertised it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Global {
    pub name: u32,
    pub interface: String,
    pub version: u32,
}

/// The compositor's `wl_display.error`. It closes the connection next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolError {
    pub object: u32,
    pub code: u32,
    pub message: String,
}

/// Why a request was not queued.
#[derive(Debug)]
pub enum SendError {
    /// The request is longer than any peer would read.
    TooLong(TooLong),
    /// The connection would not take it.
    Connection(ConnectionError),
}

impl fmt::Display for SendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SendError::TooLong(error) => write!(f, "{error}"),
            SendError::Connection(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SendError {}

/// A message, sorted by whose it is.
#[derive(Debug)]
pub enum Received {
    /// `wl_display.error`.
    Error(ProtocolError),
    /// A display or registry event the session took in: an id the compositor
    /// let go of, or a global that came or went.
    Handled,
    /// A display or registry event that could not be read.
    Unreadable(Incoming, DecodeError),
    /// An event on any other object, for the caller to read.
    Event(Incoming),
}

/// One client's connection, with what every client keeps for it.
pub struct Session {
    conn: Connection,
    next_id: u32,
    registry: u32,
    objects: HashMap<u32, &'static str>,
    globals: Vec<Global>,
}

impl Session {
    /// A session on a connected stream. Nothing is sent yet.
    pub fn new(stream: UnixStream) -> io::Result<Self> {
        Ok(Session {
            conn: Connection::new(stream)?,
            next_id: DISPLAY_ID + 1,
            registry: 0,
            objects: HashMap::from([(DISPLAY_ID, wl_display::NAME)]),
            globals: Vec::new(),
        })
    }

    /// The connection underneath, for a client that reads or writes it in a
    /// way of its own.
    pub fn connection(&mut self) -> &mut Connection {
        &mut self.conn
    }

    pub fn stream(&self) -> &UnixStream {
        self.conn.stream()
    }

    /// The descriptors that have arrived and no message has taken yet.
    pub fn fds(&mut self) -> &mut VecDeque<OwnedFd> {
        self.conn.fds()
    }

    /// The next free id, for an object whose interface the caller keeps.
    pub fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1).max(DISPLAY_ID + 1);
        id
    }

    /// The next free id, for an object of this interface.
    pub fn new_id(&mut self, interface: &'static str) -> NewId {
        let id = self.alloc_id();
        self.objects.insert(id, interface);
        NewId(id)
    }

    /// Records an object the compositor made, so its events can be read.
    pub fn adopt(&mut self, object: u32, interface: &'static str) {
        self.objects.insert(object, interface);
    }

    /// Forgets an object, as `wl_display.delete_id` asks.
    pub fn forget(&mut self, object: u32) {
        self.objects.remove(&object);
    }

    /// The interface of an object this end made with [`Session::new_id`] or
    /// took with [`Session::adopt`], until the compositor deletes its id.
    pub fn interface(&self, object: u32) -> Option<&'static str> {
        self.objects.get(&object).copied()
    }

    /// The registry's id, or zero before [`Session::get_registry`].
    pub fn registry(&self) -> u32 {
        self.registry
    }

    /// The globals the registry has advertised and not removed, oldest first,
    /// as far as its events have been taken in.
    pub fn globals(&self) -> &[Global] {
        &self.globals
    }

    /// The first advertised global of an interface.
    pub fn global(&self, interface: &str) -> Option<&Global> {
        self.globals.iter().find(|global| global.interface == interface)
    }

    /// Queues a request on an object. [`Session::flush`] or
    /// [`Session::flush_before`] sends it.
    pub fn queue(&mut self, object: u32, request: impl Encode) -> Result<(), SendError> {
        let (bytes, fds) = request.to_message(object).map_err(SendError::TooLong)?;
        self.conn.queue(bytes, fds).map_err(SendError::Connection)
    }

    /// Queues `wl_display.get_registry` and returns the registry's id.
    pub fn get_registry(&mut self) -> Result<u32, SendError> {
        let registry = self.new_id(wl_registry::NAME);
        self.registry = registry.0;
        self.queue(DISPLAY_ID, wl_display::Request::GetRegistry { registry })?;
        Ok(registry.0)
    }

    /// Queues `wl_display.sync` and returns the callback's id. Its one event
    /// comes once the compositor has handled every request before it.
    pub fn sync(&mut self) -> Result<u32, SendError> {
        let callback = self.new_id(wl_callback::NAME);
        self.queue(DISPLAY_ID, wl_display::Request::Sync { callback })?;
        Ok(callback.0)
    }

    /// Queues `wl_registry.bind` for the global numbered `name`, as an
    /// object of `interface` at `version`, and returns the object's id.
    pub fn bind(&mut self, name: u32, interface: &'static str, version: u32) -> Result<u32, SendError> {
        let id = self.new_id(interface).0;
        self.queue(
            self.registry,
            wl_registry::Request::Bind {
                name,
                id: DynamicNewId {
                    interface: interface.to_string(),
                    version,
                    id,
                },
            },
        )?;
        Ok(id)
    }

    /// Writes as much as the socket takes, without waiting. Returns whether
    /// everything went.
    pub fn flush(&mut self) -> Result<bool, ConnectionError> {
        self.conn.flush()
    }

    /// Writes what is queued, waiting for the compositor to read until
    /// `deadline`, in waits of `slice` at the longest. Returns whether
    /// everything went.
    pub fn flush_before(&mut self, deadline: Instant, slice: Duration) -> Result<bool, ConnectionError> {
        while !self.conn.flush()? {
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(false);
            }
            let _ = self.wait_writable(left.min(slice));
        }
        Ok(true)
    }

    /// The next whole message of those that have arrived, without waiting.
    pub fn next_ready(&mut self) -> Result<Option<Incoming>, ConnectionError> {
        loop {
            if let Some(incoming) = self.conn.next_message()? {
                return Ok(Some(incoming));
            }
            if self.conn.fill()? == 0 {
                return Ok(None);
            }
        }
    }

    /// The next whole message, waiting for one until `deadline`, in waits of
    /// `slice` at the longest. What has arrived is read before the deadline
    /// is looked at, so a message that is there is never missed for it.
    pub fn next_before(&mut self, deadline: Instant, slice: Duration) -> Result<Option<Incoming>, ConnectionError> {
        loop {
            if let Some(incoming) = self.next_ready()? {
                return Ok(Some(incoming));
            }
            let left = deadline.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Ok(None);
            }
            let _ = self.wait_readable(left.min(slice));
        }
    }

    /// Waits until the socket has something to read, for `timeout` at the
    /// longest. A signal ends the wait early.
    pub fn wait_readable(&self, timeout: Duration) -> io::Result<()> {
        self.wait(PollFlags::IN, timeout)
    }

    /// Waits until the socket takes more, for `timeout` at the longest. A
    /// signal ends the wait early.
    pub fn wait_writable(&self, timeout: Duration) -> io::Result<()> {
        self.wait(PollFlags::OUT, timeout)
    }

    fn wait(&self, flags: PollFlags, timeout: Duration) -> io::Result<()> {
        let mut fds = [PollFd::new(self.conn.stream(), flags)];
        let timeout = Timespec {
            tv_sec: i64::try_from(timeout.as_secs()).unwrap_or(i64::MAX),
            tv_nsec: i64::from(timeout.subsec_nanos()),
        };
        match poll(&mut fds, Some(&timeout)) {
            Ok(_) | Err(rustix::io::Errno::INTR) => Ok(()),
            Err(errno) => Err(errno.into()),
        }
    }

    /// Takes in a `wl_display` event: a deleted id is forgotten, and an
    /// error is handed back.
    pub fn display_event(&mut self, event: wl_display::Event) -> Option<ProtocolError> {
        match event {
            wl_display::Event::Error {
                object_id,
                code,
                message,
            } => Some(ProtocolError {
                object: object_id.0,
                code,
                message,
            }),
            wl_display::Event::DeleteId { id } => {
                self.forget(id);
                None
            }
        }
    }

    /// Takes in a `wl_registry` event, keeping [`Session::globals`] as the
    /// registry has them.
    pub fn registry_event(&mut self, event: wl_registry::Event) {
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
            wl_registry::Event::GlobalRemove { name } => self.globals.retain(|global| global.name != name),
        }
    }

    /// Sorts a message: the display's and the registry's events are taken
    /// in here, and every other object's is handed back unread.
    pub fn sort(&mut self, incoming: Incoming) -> Received {
        let object = incoming.header.object;
        if object == DISPLAY_ID {
            let event = wl_display::Event::decode(
                incoming.header.opcode,
                &mut ArgReader::new(&incoming.body, self.conn.fds()),
            );
            return match event.map(|event| self.display_event(event)) {
                Ok(Some(error)) => Received::Error(error),
                Ok(None) => Received::Handled,
                Err(error) => Received::Unreadable(incoming, error),
            };
        }
        if object == self.registry && self.registry != 0 {
            let event = wl_registry::Event::decode(
                incoming.header.opcode,
                &mut ArgReader::new(&incoming.body, self.conn.fds()),
            );
            return match event {
                Ok(event) => {
                    self.registry_event(event);
                    Received::Handled
                }
                Err(error) => Received::Unreadable(incoming, error),
            };
        }
        Received::Event(incoming)
    }
}

#[cfg(test)]
mod tests {
    use std::{os::unix::net::UnixListener, path::PathBuf};

    use super::*;
    use crate::{
        codec::{ArgWriter, ObjectId},
        protocol::xdg_shell::xdg_toplevel,
        socket::MAX_BYTES_OUT,
    };

    const SOON: Duration = Duration::from_secs(5);
    const SLICE: Duration = Duration::from_millis(20);

    /// The compositor's end of a socket pair, scripted by each test.
    struct Peer(Connection);

    fn pair() -> (Session, Peer) {
        let (ours, theirs) = UnixStream::pair().unwrap();
        (Session::new(ours).unwrap(), Peer(Connection::new(theirs).unwrap()))
    }

    impl Peer {
        fn send(&mut self, object: u32, opcode: u16, write: impl FnOnce(&mut ArgWriter)) {
            let mut out = ArgWriter::default();
            write(&mut out);
            let (bytes, fds) = out.finish(object, opcode).unwrap();
            self.0.queue(bytes, fds).unwrap();
            assert!(self.0.flush().unwrap());
        }

        fn global(&mut self, registry: u32, name: u32, interface: &str, version: u32) {
            self.send(registry, 0, |out| {
                out.uint(name);
                out.string(interface);
                out.uint(version);
            });
        }

        fn request(&mut self) -> Incoming {
            let deadline = Instant::now() + SOON;
            loop {
                if let Some(incoming) = self.0.next_message().unwrap() {
                    return incoming;
                }
                self.0.fill().unwrap();
                assert!(Instant::now() < deadline, "the session sent no request");
            }
        }
    }

    fn next(session: &mut Session) -> Received {
        let incoming = session
            .next_before(Instant::now() + SOON, SLICE)
            .unwrap()
            .expect("no message arrived");
        session.sort(incoming)
    }

    /// A directory of this test's own, removed when the test ends.
    struct SocketDir(PathBuf);

    impl SocketDir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("fulcrum-wire-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            SocketDir(dir)
        }

        fn socket(&self) -> PathBuf {
            self.0.join("socket")
        }
    }

    impl Drop for SocketDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A listening socket whose queue holds one connection and is full.
    fn full_listener(path: &Path) -> (OwnedFd, UnixStream) {
        let listener =
            rustix::net::socket_with(AddressFamily::UNIX, SocketType::STREAM, SocketFlags::CLOEXEC, None).unwrap();
        rustix::net::bind(&listener, &SocketAddrUnix::new(path).unwrap()).unwrap();
        rustix::net::listen(&listener, 0).unwrap();
        let held = UnixStream::connect(path).unwrap();
        (listener, held)
    }

    #[test]
    fn ids_count_up_from_two_and_keep_their_interfaces() {
        let (mut session, _peer) = pair();
        assert_eq!(session.interface(DISPLAY_ID), Some(wl_display::NAME));
        assert_eq!(session.alloc_id(), 2);
        assert_eq!(session.new_id(wl_callback::NAME), NewId(3));
        assert_eq!(session.alloc_id(), 4);
        assert_eq!(session.interface(2), None);
        assert_eq!(session.interface(3), Some(wl_callback::NAME));
        session.adopt(0xff00_0000, wl_registry::NAME);
        assert_eq!(session.interface(0xff00_0000), Some(wl_registry::NAME));
        session.forget(0xff00_0000);
        assert_eq!(session.interface(0xff00_0000), None);
    }

    #[test]
    fn ids_never_wrap_onto_the_display() {
        let (mut session, _peer) = pair();
        session.next_id = u32::MAX;
        assert_eq!(session.alloc_id(), u32::MAX);
        assert_eq!(session.alloc_id(), 2);
    }

    #[test]
    fn the_registry_is_asked_for_and_its_globals_are_kept() {
        let (mut session, mut peer) = pair();
        assert_eq!(session.registry(), 0);
        let registry = session.get_registry().unwrap();
        assert_eq!((registry, session.registry()), (2, 2));
        assert_eq!(session.interface(registry), Some(wl_registry::NAME));
        assert!(session.flush_before(Instant::now() + SOON, SLICE).unwrap());

        let asked = peer.request();
        assert_eq!((asked.header.object, asked.header.opcode), (DISPLAY_ID, 1));
        let mut fds = VecDeque::new();
        assert_eq!(ArgReader::new(&asked.body, &mut fds).uint().unwrap(), registry);

        peer.global(registry, 1, "wl_shm", 1);
        peer.global(registry, 2, "wl_output", 4);
        peer.global(registry, 3, "wl_output", 3);
        peer.send(registry, 1, |out| out.uint(1));
        for _ in 0..4 {
            assert!(matches!(next(&mut session), Received::Handled));
        }
        assert_eq!(
            session.globals(),
            [
                Global {
                    name: 2,
                    interface: "wl_output".into(),
                    version: 4
                },
                Global {
                    name: 3,
                    interface: "wl_output".into(),
                    version: 3
                },
            ]
        );
        assert_eq!(session.global("wl_output").map(|global| global.name), Some(2));
        assert_eq!(session.global("wl_shm"), None);
    }

    #[test]
    fn a_bind_and_a_sync_go_out_as_the_protocol_writes_them() {
        let (mut session, mut peer) = pair();
        let registry = session.get_registry().unwrap();
        let bound = session.bind(7, "wl_shm", 1).unwrap();
        let callback = session.sync().unwrap();
        assert_eq!((bound, callback), (3, 4));
        assert_eq!(session.interface(bound), Some("wl_shm"));
        assert_eq!(session.interface(callback), Some(wl_callback::NAME));
        assert!(session.flush().unwrap());

        peer.request();
        let bind = peer.request();
        assert_eq!((bind.header.object, bind.header.opcode), (registry, 0));
        let mut fds = VecDeque::new();
        let mut args = ArgReader::new(&bind.body, &mut fds);
        assert_eq!(args.uint().unwrap(), 7);
        assert_eq!(args.string().unwrap(), "wl_shm");
        assert_eq!(args.uint().unwrap(), 1);
        assert_eq!(args.uint().unwrap(), bound);
        let sync = peer.request();
        assert_eq!((sync.header.object, sync.header.opcode), (DISPLAY_ID, 0));
        assert_eq!(ArgReader::new(&sync.body, &mut fds).uint().unwrap(), callback);
    }

    #[test]
    fn a_display_error_is_handed_back() {
        let (mut session, mut peer) = pair();
        peer.send(DISPLAY_ID, 0, |out| {
            out.object(ObjectId(5));
            out.uint(3);
            out.string("no such object");
        });
        let Received::Error(error) = next(&mut session) else {
            panic!("the error was not handed back");
        };
        assert_eq!(
            error,
            ProtocolError {
                object: 5,
                code: 3,
                message: "no such object".into()
            }
        );
    }

    #[test]
    fn a_deleted_id_is_forgotten() {
        let (mut session, mut peer) = pair();
        let callback = session.new_id(wl_callback::NAME).0;
        peer.send(DISPLAY_ID, 1, |out| out.uint(callback));
        assert!(matches!(next(&mut session), Received::Handled));
        assert_eq!(session.interface(callback), None);
    }

    #[test]
    fn an_event_on_another_object_is_handed_back_unread() {
        let (mut session, mut peer) = pair();
        session.get_registry().unwrap();
        let callback = session.new_id(wl_callback::NAME).0;
        peer.send(callback, 0, |out| out.uint(41));
        let Received::Event(incoming) = next(&mut session) else {
            panic!("the event was not handed back");
        };
        assert_eq!((incoming.header.object, incoming.header.opcode), (callback, 0));
        let mut fds = VecDeque::new();
        assert_eq!(ArgReader::new(&incoming.body, &mut fds).uint().unwrap(), 41);
    }

    #[test]
    fn a_display_or_registry_event_that_cannot_be_read_is_handed_back_with_why() {
        let (mut session, mut peer) = pair();
        let registry = session.get_registry().unwrap();
        peer.send(DISPLAY_ID, 9, |_| {});
        peer.send(registry, 0, |out| out.uint(1));
        for object in [DISPLAY_ID, registry] {
            let Received::Unreadable(incoming, _) = next(&mut session) else {
                panic!("the event on object {object} was read");
            };
            assert_eq!(incoming.header.object, object);
        }
        assert_eq!(session.globals(), []);
    }

    #[test]
    fn a_session_without_a_registry_takes_no_event_for_one() {
        let (mut session, mut peer) = pair();
        peer.global(0, 1, "wl_shm", 1);
        assert!(matches!(next(&mut session), Received::Event(_)));
        assert_eq!(session.globals(), []);
    }

    #[test]
    fn a_read_waits_until_its_deadline_and_no_longer() {
        let (mut session, _peer) = pair();
        let wait = Duration::from_millis(60);
        let start = Instant::now();
        assert!(session.next_before(start + wait, SLICE).unwrap().is_none());
        assert!(start.elapsed() >= wait);
        assert!(start.elapsed() < SOON);
        assert!(session.next_ready().unwrap().is_none());
    }

    #[test]
    fn what_has_arrived_is_read_even_past_the_deadline() {
        let (mut session, mut peer) = pair();
        peer.send(7, 0, |out| out.uint(1));
        let past = Instant::now();
        assert!(session.next_before(past, SLICE).unwrap().is_some());
        assert!(session.next_before(past, SLICE).unwrap().is_none());
    }

    #[test]
    fn a_closed_connection_is_an_error_once_its_messages_are_read() {
        let (mut session, mut peer) = pair();
        peer.send(7, 0, |out| out.uint(1));
        drop(peer);
        assert!(session.next_before(Instant::now() + SOON, SLICE).unwrap().is_some());
        assert!(matches!(
            session.next_before(Instant::now() + SOON, SLICE),
            Err(ConnectionError::Closed)
        ));
    }

    #[test]
    fn a_write_waits_for_a_peer_that_reads_late_and_gives_up_at_its_deadline() {
        let (mut session, mut peer) = pair();
        let mut queued = 0;
        while queued < MAX_BYTES_OUT / 2 {
            session
                .queue(DISPLAY_ID, wl_display::Request::Sync { callback: NewId(2) })
                .unwrap();
            queued += 12;
        }
        let wait = Duration::from_millis(60);
        let start = Instant::now();
        assert!(!session.flush_before(start + wait, SLICE).unwrap());
        assert!(start.elapsed() >= wait);

        let reader = std::thread::spawn(move || {
            let mut read = 0;
            while read < queued {
                read += peer.0.fill().unwrap();
                while peer.0.next_message().unwrap().is_some() {}
            }
        });
        assert!(session.flush_before(Instant::now() + SOON, SLICE).unwrap());
        reader.join().unwrap();
    }

    #[test]
    fn a_request_too_long_for_the_wire_is_refused_before_it_is_queued() {
        let (mut session, _peer) = pair();
        let title = "x".repeat(5000);
        let error = session.queue(7, xdg_toplevel::Request::SetTitle { title }).unwrap_err();
        assert!(matches!(error, SendError::TooLong(_)));
        assert_eq!(session.connection().waiting(), 0);
    }

    #[test]
    fn every_way_of_connecting_reaches_a_listening_socket() {
        let dir = SocketDir::new("listening");
        let path = dir.socket();
        let listener = UnixListener::bind(&path).unwrap();
        for wait in [
            Connect::Blocking,
            Connect::Before(Instant::now() + SOON),
            Connect::NonBlocking,
        ] {
            let stream = connect(&path, wait).unwrap();
            let (accepted, _) = listener.accept().unwrap();
            let (mut session, mut peer) = (Session::new(stream).unwrap(), Peer(Connection::new(accepted).unwrap()));
            session.sync().unwrap();
            assert!(session.flush().unwrap());
            assert_eq!(peer.request().header.object, DISPLAY_ID);
        }
    }

    #[test]
    fn a_socket_nothing_listens_on_refuses_every_way_of_connecting() {
        let dir = SocketDir::new("missing");
        let path = dir.socket();
        for wait in [
            Connect::Blocking,
            Connect::Before(Instant::now() + SOON),
            Connect::NonBlocking,
        ] {
            let error = connect(&path, wait).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::NotFound, "{wait:?}");
        }
    }

    #[test]
    fn a_full_queue_refuses_a_non_blocking_connect_at_once() {
        let dir = SocketDir::new("full-at-once");
        let path = dir.socket();
        let _full = full_listener(&path);
        let start = Instant::now();
        let error = connect(&path, Connect::NonBlocking).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(start.elapsed() < SOON);
    }

    #[test]
    fn a_full_queue_holds_a_bounded_connect_until_its_deadline() {
        let dir = SocketDir::new("full-until");
        let path = dir.socket();
        let _full = full_listener(&path);
        let wait = Duration::from_millis(80);
        let start = Instant::now();
        let error = connect(&path, Connect::Before(start + wait)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WouldBlock);
        assert!(start.elapsed() >= wait / 2);
        assert!(start.elapsed() < SOON);
    }
}
