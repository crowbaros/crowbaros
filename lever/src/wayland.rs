//! Wayland client for Lever (`--fulcrum-wayland-socket` and per-thread sockets),
//! native-resolution `ext-image-copy-capture-v1` frame capture, scaling/PNG
//! encoding, and an off-loop capture worker thread (CrowbarOS #531, #525).

use crate::fulcrum::{
    CapturePayload, DesktopContext, DesktopDisplay, DesktopWindow, FulcrumError, WindowRect, sanitize_label,
};
use fulcrum_wire::{
    ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, Incoming, NewId, ObjectId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_tree_bridge_v1,
            crowbar_agent_tree_update_v1, crowbar_thread_socket_v1,
        },
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_image_capture_source_v1,
            ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        wayland::{wl_buffer, wl_callback, wl_display, wl_output, wl_registry, wl_shm, wl_shm_pool},
    },
};
use rustix::{
    event::{PollFd, PollFlags, Timespec, poll},
    fs::{MemfdFlags, ftruncate, memfd_create},
    io::{pread, read, write},
    pipe::{PipeFlags, pipe_with},
};
use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    os::{
        fd::{AsRawFd, OwnedFd, RawFd},
        unix::net::UnixStream,
    },
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc,
    },
    thread::JoinHandle,
    time::{Duration, Instant},
};

/// Longest edge of an encoded capture sent to a Model (pixels).
pub const MAX_CAPTURE_EDGE: u32 = 1920;
/// Lossless PNG byte budget (512 KiB). Captures at or below this size are
/// always sent as lossless PNG; captures still over this budget after balanced
/// PNG compression are sent as lossy JPEG (ADR 0047, #538).
pub const CAPTURE_LOSSLESS_BUDGET_BYTES: usize = 512 * 1024;
/// Lossy JPEG quality (0-100) used when a capture exceeds [`CAPTURE_LOSSLESS_BUDGET_BYTES`].
pub const CAPTURE_JPEG_QUALITY: u8 = 80;
/// Maximum encoded image byte size accepted for a capture (6 MiB).
pub const MAX_CAPTURE_IMAGE_BYTES: usize = 6 * 1024 * 1024;
/// Maximum raw buffer size Lever will allocate for one incoming capture frame (256 MiB).
const MAX_RAW_CAPTURE_BYTES: usize = 256 * 1024 * 1024;

pub(crate) const DISPLAY_ID: u32 = 1;

#[derive(Debug, Clone)]
pub(crate) struct Global {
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
    registry_id: u32,
    pub(crate) globals: Vec<Global>,
}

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
    let rc = unsafe { libc::connect(fd, (&addr as *const libc::sockaddr_un).cast(), addr_len) };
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

/// Desktop-context window lifecycle event emitted by Fulcrum over
/// `crowbar_agent_context_v1`. Carries only desktop-context metadata
/// (`id`, `app_id`, `title`, `workspace`), never window contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WindowEvent {
    Opened(DesktopWindow),
    Closed(DesktopWindow),
}

const MAX_PENDING_WINDOW_EVENTS: usize = 128;

#[derive(Default)]
struct ContextCache {
    workspace: i32,
    active_window: Option<String>,
    locked: bool,
    pointer_display: Option<String>,
    displays: BTreeMap<String, DesktopDisplay>,
    windows: BTreeMap<String, DesktopWindow>,
    received_done: bool,
    batch_opened: Vec<String>,
    batch_closed: Vec<DesktopWindow>,
    pending_events: VecDeque<WindowEvent>,
}

impl ContextCache {
    fn push_event(&mut self, ev: WindowEvent) {
        while self.pending_events.len() >= MAX_PENDING_WINDOW_EVENTS {
            self.pending_events.pop_front();
        }
        self.pending_events.push_back(ev);
    }

    fn take_window_events(&mut self) -> Vec<WindowEvent> {
        self.pending_events.drain(..).collect()
    }

    fn apply(&mut self, event: crowbar_agent_context_v1::Event) {
        match event {
            crowbar_agent_context_v1::Event::State {
                workspace,
                active_window,
                locked,
                pointer_display,
            } => {
                self.workspace = workspace as i32;
                self.active_window = active_window.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty());
                self.locked = locked != 0;
                self.pointer_display = pointer_display.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty());
            }
            crowbar_agent_context_v1::Event::Display {
                name,
                width,
                height,
                x,
                y,
                scale,
            } => {
                let clean_name = sanitize_label(&name);
                if !clean_name.is_empty() {
                    self.displays.insert(
                        name,
                        DesktopDisplay {
                            name: clean_name,
                            width,
                            height,
                            x,
                            y,
                            scale: scale as i32,
                        },
                    );
                }
            }
            crowbar_agent_context_v1::Event::DisplayRemoved { name } => {
                self.displays.remove(&name);
            }
            crowbar_agent_context_v1::Event::Window {
                id,
                app_id,
                title,
                workspace,
                display,
                mode,
                x,
                y,
                width,
                height,
                attention,
                thread,
            } => {
                let mode_str = match mode {
                    crowbar_agent_context_v1::window_mode::FLOATING => "floating",
                    crowbar_agent_context_v1::window_mode::TILED => "tiled",
                    crowbar_agent_context_v1::window_mode::MAXIMIZED => "maximized",
                    crowbar_agent_context_v1::window_mode::FULLSCREEN => "fullscreen",
                    _ => "floating",
                };
                let clean_id = sanitize_label(&id);
                let existed = self.windows.contains_key(&id);
                self.windows.insert(
                    id.clone(),
                    DesktopWindow {
                        id: clean_id,
                        app_id: sanitize_label(&app_id),
                        title: sanitize_label(&title),
                        workspace: workspace as i32,
                        display: display.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty()),
                        mode: Some(mode_str.to_string()),
                        rect: Some(WindowRect { x, y, width, height }),
                        attention: attention != 0,
                        thread: thread.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty()),
                    },
                );
                if self.received_done && !existed && !self.batch_opened.contains(&id) {
                    self.batch_opened.push(id);
                }
            }
            crowbar_agent_context_v1::Event::WindowClosed { id } => {
                if let Some(removed) = self.windows.remove(&id)
                    && self.received_done
                {
                    if let Some(pos) = self.batch_opened.iter().position(|opened| opened == &id) {
                        self.batch_opened.remove(pos);
                    }
                    self.batch_closed.push(removed.lean());
                }
            }
            crowbar_agent_context_v1::Event::Done => {
                if !self.received_done {
                    self.received_done = true;
                    self.batch_opened.clear();
                    self.batch_closed.clear();
                } else {
                    let closed = std::mem::take(&mut self.batch_closed);
                    for win in closed {
                        self.push_event(WindowEvent::Closed(win));
                    }
                    let opened = std::mem::take(&mut self.batch_opened);
                    for id in opened {
                        if let Some(win) = self.windows.get(&id) {
                            self.push_event(WindowEvent::Opened(win.lean()));
                        }
                    }
                }
            }
        }
    }

    /// The window's preferred scale in 120ths, matching Fulcrum's
    /// `preferred_scale` / `outputs_for_surface` from desktop context:
    /// - A visited Agent's workspace window (`workspace == 0` with
    ///   `display: Some(...)`) enters only that visited display.
    /// - An unvisited non-thread window in an Agent's workspace
    ///   (`workspace == 0`, `display: None`, `thread: None`) is inactive
    ///   offscreen and uses `SCALE_ONE` (120).
    /// - Otherwise — including person's workspaces (and thread-opened windows
    ///   moved to them) as well as unvisited Agent's workspaces whose
    ///   thread-owned windows remain active offscreen (ADR 0046) — intersect
    ///   the window's logical rectangle against each display's logical
    ///   rectangle (`output.logical_size()` from physical mode pixels and
    ///   `scale_120`), taking the largest scale, or falling back to its named
    ///   display or `SCALE_ONE`.
    fn window_scale_120(&self, window_id: &str) -> u32 {
        let Some(window) = self.windows.get(window_id) else {
            return crate::tree::bridge::SCALE_ONE;
        };
        let named_scale = window
            .display
            .as_deref()
            .and_then(|name| self.displays.get(name))
            .filter(|d| d.scale > 0)
            .map_or(crate::tree::bridge::SCALE_ONE, |d| d.scale as u32);
        if window.workspace == 0 {
            if window.display.is_some() {
                return named_scale;
            }
            if window.thread.is_none() {
                return crate::tree::bridge::SCALE_ONE;
            }
        }
        if let Some(rect) = &window.rect {
            let mut best: Option<u32> = None;
            for display in self.displays.values() {
                if display.scale <= 0 {
                    continue;
                }
                let scale = i64::from(display.scale);
                let logical_w = (i64::from(display.width) * 120 + scale / 2) / scale;
                let logical_h = (i64::from(display.height) * 120 + scale / 2) / scale;
                let overlaps = i64::from(rect.x) < i64::from(display.x) + logical_w
                    && i64::from(rect.x) + i64::from(rect.width) > i64::from(display.x)
                    && i64::from(rect.y) < i64::from(display.y) + logical_h
                    && i64::from(rect.y) + i64::from(rect.height) > i64::from(display.y);
                if overlaps {
                    let s = display.scale as u32;
                    best = Some(best.map_or(s, |b| b.max(s)));
                }
            }
            if let Some(scale) = best {
                return scale;
            }
        }
        named_scale
    }

    fn to_desktop_context(&self) -> DesktopContext {
        let mut windows: Vec<DesktopWindow> = self.windows.values().cloned().collect();
        windows.sort_by(|a, b| {
            let ka =
                a.id.strip_prefix("0x")
                    .and_then(|hex| u64::from_str_radix(hex, 16).ok())
                    .unwrap_or(u64::MAX);
            let kb =
                b.id.strip_prefix("0x")
                    .and_then(|hex| u64::from_str_radix(hex, 16).ok())
                    .unwrap_or(u64::MAX);
            ka.cmp(&kb).then_with(|| a.id.cmp(&b.id))
        });
        let displays: Vec<DesktopDisplay> = self.displays.values().cloned().collect();
        let active = self
            .active_window
            .as_deref()
            .and_then(|id| windows.iter().find(|w| w.id == id).cloned());
        DesktopContext {
            workspace: self.workspace,
            active,
            locked: self.locked,
            pointer_display: self.pointer_display.clone(),
            windows,
            displays,
            delta: None,
        }
    }
}

struct LiveThreadSocket {
    object_id: u32,
    path: PathBuf,
}

fn refresh_tree_watch_scales(
    context: &ContextCache,
    tree_watches: &mut HashMap<String, crate::tree::bridge::Watch>,
    tree_events: &mut VecDeque<TreeBridgeEvent>,
) {
    for (window_id, watch) in tree_watches.iter_mut() {
        let scale_120 = context.window_scale_120(window_id);
        if watch.scale_120 != scale_120 {
            watch.scale_120 = scale_120;
            tree_events.push_back(TreeBridgeEvent::Watch(watch.clone()));
        }
    }
}

struct ManagerConn {
    raw: RawWayland,
    manager_id: u32,
    context_id: Option<u32>,
    context: ContextCache,
    threads: HashMap<String, LiveThreadSocket>,
    ephemeral: HashMap<u32, PathBuf>,
    /// The tree bridge's object, when Fulcrum offers it (#530).
    tree_bridge_id: Option<u32>,
    /// Watched windows, kept so a display scale change on `context` refreshes
    /// the watch's `scale_120` for the bridge.
    tree_watches: HashMap<String, crate::tree::bridge::Watch>,
    /// What Fulcrum told the tree bridge, not yet taken.
    tree_events: VecDeque<TreeBridgeEvent>,
    /// The tree updates sent and not yet answered: the window, and whether the
    /// update was the whole tree.
    tree_updates: HashMap<u32, (String, bool)>,
}

/// What Fulcrum tells Lever's tree bridge (#530).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeBridgeEvent {
    Watch(crate::tree::bridge::Watch),
    Unwatch(String),
    /// Fulcrum refused a change to this window's tree: the bridge gives the
    /// whole tree again, at once unless what was refused was the whole tree.
    Refused {
        window_id: String,
        whole: bool,
    },
}

/// Lever's single persistent Wayland connection to Fulcrum's
/// `--agent-wayland-socket`, managing per-thread Wayland sockets over
/// `crowbar_agent_manager_v1`.
pub struct FulcrumWaylandManager {
    socket_path: PathBuf,
    conn: Option<ManagerConn>,
    last_connect_attempt: Option<Instant>,
    reconnect_generation: u64,
}

#[derive(Debug)]
enum SocketCreateError {
    /// Connection dropped, EOF, or broken pipe — safe to drop `self.conn` and reconnect once.
    Transport(String),
    /// Protocol-level refusal (`Failed` event) or timeout while Fulcrum is alive —
    /// MUST NOT drop `self.conn` (which would destroy every other thread's Wayland socket).
    Refused(String),
}

impl SocketCreateError {
    fn into_message(self) -> String {
        match self {
            Self::Transport(m) | Self::Refused(m) => m,
        }
    }
}

impl FulcrumWaylandManager {
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            conn: None,
            last_connect_attempt: None,
            reconnect_generation: 0,
        }
    }

    /// Monotonically increases whenever Lever establishes or drops a manager
    /// connection to Fulcrum (e.g. after Fulcrum restarts), so Lever can mark
    /// running per-thread harnesses stale and respawn them with fresh
    /// `WAYLAND_DISPLAY` sockets.
    pub fn reconnect_generation(&self) -> u64 {
        self.reconnect_generation
    }

    pub fn raw_fd(&self) -> Option<RawFd> {
        self.conn.as_ref().map(|c| c.raw.raw_fd())
    }

    pub fn try_connect(&mut self, timeout: Duration) {
        self.last_connect_attempt = Some(Instant::now());
        let deadline = Instant::now() + timeout;
        let _ = self.ensure_connected(deadline);
    }

    pub fn next_reconnect_wait(&self, min_interval: Duration) -> Option<Duration> {
        if let Some(conn) = self.conn.as_ref() {
            if !conn.raw.is_peer_closed() {
                return None;
            }
            return Some(Duration::ZERO);
        }
        match self.last_connect_attempt {
            Some(last) => Some(min_interval.saturating_sub(last.elapsed())),
            None => Some(Duration::ZERO),
        }
    }

    fn drop_connection(&mut self) {
        if self.conn.take().is_some() {
            self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
        }
    }

    fn drop_if_peer_closed(&mut self) -> bool {
        if self.conn.as_ref().is_some_and(|c| c.raw.is_peer_closed()) {
            self.drop_connection();
            self.last_connect_attempt = None;
            true
        } else {
            false
        }
    }

    pub fn reconnect_if_needed(&mut self, timeout: Duration, min_interval: Duration, force: bool) -> bool {
        let just_dropped = self.drop_if_peer_closed();
        if self.conn.is_some() {
            return true;
        }
        if !force
            && !just_dropped
            && self
                .last_connect_attempt
                .is_some_and(|last| last.elapsed() < min_interval)
        {
            return false;
        }
        self.try_connect(timeout);
        self.conn.is_some()
    }

    fn ensure_connected(&mut self, deadline: Instant) -> Result<&mut ManagerConn, String> {
        self.drop_if_peer_closed();
        if self.conn.is_none() {
            let mut raw = RawWayland::connect(&self.socket_path, deadline)
                .map_err(|e| format!("Could not connect to Fulcrum Wayland socket: {e}"))?;
            let sync_id = raw.alloc_id();
            raw.send(
                DISPLAY_ID,
                wl_display::Request::Sync {
                    callback: NewId(sync_id),
                },
                deadline,
            )
            .map_err(|e| format!("Fulcrum Wayland handshake failed: {e}"))?;
            loop {
                let Some(msg) = raw
                    .next_event(deadline)
                    .map_err(|e| format!("Fulcrum Wayland handshake failed: {e}"))?
                else {
                    return Err("Timed out during Fulcrum Wayland handshake".to_string());
                };
                if msg.header.object == sync_id {
                    break;
                }
            }
            let manager_id = raw
                .bind_global(crowbar_agent_manager_v1::NAME, 1, deadline)
                .map_err(|e| format!("Fulcrum Wayland socket missing manager global: {e}"))?;
            let context_id = match raw.bind_global(crowbar_agent_context_v1::NAME, 1, deadline) {
                Ok(id) => Some(id),
                Err(WireError::MissingGlobal(_)) => None,
                Err(e) => return Err(format!("Fulcrum Wayland context bind failed: {e}")),
            };
            let tree_bridge_id = match raw.bind_global(crowbar_agent_tree_bridge_v1::NAME, 1, deadline) {
                Ok(id) => Some(id),
                Err(WireError::MissingGlobal(_)) => None,
                Err(e) => return Err(format!("Fulcrum Wayland tree bridge bind failed: {e}")),
            };
            self.conn = Some(ManagerConn {
                raw,
                manager_id,
                context_id,
                context: ContextCache::default(),
                threads: HashMap::new(),
                ephemeral: HashMap::new(),
                tree_bridge_id,
                tree_watches: HashMap::new(),
                tree_events: VecDeque::new(),
                tree_updates: HashMap::new(),
            });
            self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
        }
        Ok(self.conn.as_mut().expect("manager conn initialized"))
    }

    #[cfg(test)]
    pub fn is_connected(&self) -> bool {
        self.conn.is_some()
    }

    fn destroy_dead_socket_object(conn: &mut ManagerConn, obj_id: u32) {
        let deadline = Instant::now() + Duration::from_millis(50);
        let _ = conn
            .raw
            .send(obj_id, crowbar_thread_socket_v1::Request::Destroy, deadline);
    }

    fn handle_manager_event(conn: &mut ManagerConn, msg: Incoming) {
        let obj = msg.header.object;
        let mut reader = ArgReader::new(&msg.body, conn.raw.fds());
        if conn.context_id == Some(obj) {
            if let Ok(ev) = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader) {
                let done = matches!(ev, crowbar_agent_context_v1::Event::Done);
                conn.context.apply(ev);
                if done {
                    refresh_tree_watch_scales(&conn.context, &mut conn.tree_watches, &mut conn.tree_events);
                }
            }
            return;
        }
        if conn.tree_bridge_id == Some(obj) {
            match crowbar_agent_tree_bridge_v1::Event::decode(msg.header.opcode, &mut reader) {
                Ok(crowbar_agent_tree_bridge_v1::Event::Watch {
                    window_id,
                    pid,
                    title,
                    alike,
                    x,
                    y,
                    width,
                    height,
                    surface_width,
                    surface_height,
                }) => {
                    let scale_120 = conn.context.window_scale_120(&window_id);
                    let watch = crate::tree::bridge::Watch {
                        window_id: window_id.clone(),
                        pid,
                        title,
                        alike,
                        geometry: (x, y, width, height),
                        surface: (surface_width, surface_height),
                        scale_120,
                    };
                    conn.tree_watches.insert(window_id, watch.clone());
                    conn.tree_events.push_back(TreeBridgeEvent::Watch(watch));
                }
                Ok(crowbar_agent_tree_bridge_v1::Event::Unwatch { window_id }) => {
                    conn.tree_watches.remove(&window_id);
                    conn.tree_events.push_back(TreeBridgeEvent::Unwatch(window_id));
                }
                Err(_) => {}
            }
            return;
        }
        if let Some((window_id, whole)) = conn.tree_updates.remove(&obj) {
            if let Ok(crowbar_agent_tree_update_v1::Event::Refused { message, .. }) =
                crowbar_agent_tree_update_v1::Event::decode(msg.header.opcode, &mut reader)
            {
                eprintln!("crowbar-lever: Fulcrum refused the tree of window {window_id}: {message}");
                conn.tree_events
                    .push_back(TreeBridgeEvent::Refused { window_id, whole });
            }
            let deadline = Instant::now() + Duration::from_millis(50);
            let _ = conn
                .raw
                .send(obj, crowbar_agent_tree_update_v1::Request::Destroy, deadline);
            return;
        }
        if let Ok(crowbar_thread_socket_v1::Event::Closed) =
            crowbar_thread_socket_v1::Event::decode(msg.header.opcode, &mut reader)
        {
            let before = conn.threads.len();
            conn.threads.retain(|_, s| s.object_id != obj);
            let removed = conn.threads.len() < before || conn.ephemeral.remove(&obj).is_some();
            if removed {
                Self::destroy_dead_socket_object(conn, obj);
            }
        }
    }

    fn drain_closed_events(conn: &mut ManagerConn) -> Result<(), WireError> {
        let events = conn.raw.drain_available()?;
        for msg in events {
            Self::handle_manager_event(conn, msg);
        }
        Ok(())
    }

    /// Non-blockingly drains queued desktop-context and thread-socket events
    /// from Lever's persistent Wayland manager connection, dropping the
    /// connection if the peer closed it.
    pub fn drain_events(&mut self) {
        let Some(conn) = self.conn.as_mut() else {
            return;
        };
        if Self::drain_closed_events(conn).is_err() || conn.raw.is_peer_closed() {
            self.drop_connection();
            self.last_connect_attempt = None;
        }
    }

    /// Returns whether Fulcrum's latest cached desktop context reports the
    /// desktop as locked, if a snapshot has been received.
    pub fn is_desktop_locked(&self) -> Option<bool> {
        self.conn
            .as_ref()
            .filter(|c| c.context.received_done)
            .map(|c| c.context.locked)
    }

    fn sync_manager_conn(conn: &mut ManagerConn, deadline: Instant) -> Result<(), SocketCreateError> {
        let sync_id = conn.raw.alloc_id();
        conn.raw
            .send(
                DISPLAY_ID,
                wl_display::Request::Sync {
                    callback: NewId(sync_id),
                },
                deadline,
            )
            .map_err(|e| SocketCreateError::Transport(format!("Fulcrum Wayland sync send failed: {e}")))?;
        loop {
            let Some(msg) = conn
                .raw
                .next_event(deadline)
                .map_err(|e| SocketCreateError::Transport(format!("Fulcrum Wayland sync read failed: {e}")))?
            else {
                return Err(SocketCreateError::Refused(
                    "Timed out waiting for Fulcrum Wayland sync".to_string(),
                ));
            };
            if msg.header.object == sync_id {
                return Ok(());
            }
            Self::handle_manager_event(conn, msg);
        }
    }

    /// Fetches a fresh desktop context snapshot over `crowbar_agent_context_v1`
    /// on Lever's persistent manager connection.
    pub fn fetch_snapshot(&mut self, timeout: Duration) -> Option<DesktopContext> {
        let deadline = Instant::now() + timeout;
        let had_conn = self.conn.is_some();
        match self.fetch_snapshot_once(deadline) {
            Ok(ctx) => Some(ctx),
            Err(SocketCreateError::Transport(_)) if had_conn && Instant::now() < deadline => {
                self.drop_connection();
                self.fetch_snapshot_once(deadline).ok()
            }
            Err(_) => None,
        }
    }

    fn fetch_snapshot_once(&mut self, deadline: Instant) -> Result<DesktopContext, SocketCreateError> {
        let conn = self.ensure_connected(deadline).map_err(SocketCreateError::Transport)?;
        let Some(context_id) = conn.context_id else {
            return Err(SocketCreateError::Refused(
                "Fulcrum Wayland socket did not offer crowbar_agent_context_v1".to_string(),
            ));
        };
        conn.raw
            .send(context_id, crowbar_agent_context_v1::Request::Refresh, deadline)
            .map_err(|e| SocketCreateError::Transport(format!("context refresh failed: {e}")))?;
        Self::sync_manager_conn(conn, deadline)?;
        if !conn.context.received_done {
            return Err(SocketCreateError::Refused(
                "Fulcrum did not finish desktop context snapshot".to_string(),
            ));
        }
        Ok(conn.context.to_desktop_context())
    }

    /// Tells Fulcrum a thread's turn ended so turn-scoped (`once`) use shares
    /// and active window ownership for that thread are released immediately.
    pub fn end_turn(&mut self, thread_id: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let Ok(conn) = self.ensure_connected(deadline) else {
            return false;
        };
        if conn
            .raw
            .send(
                conn.manager_id,
                crowbar_agent_manager_v1::Request::EndTurn {
                    thread_id: thread_id.to_string(),
                },
                deadline,
            )
            .is_err()
        {
            self.drop_connection();
            return false;
        }
        match Self::sync_manager_conn(conn, deadline) {
            Ok(()) => true,
            Err(SocketCreateError::Transport(_)) => {
                self.drop_connection();
                false
            }
            Err(SocketCreateError::Refused(_)) => false,
        }
    }

    /// Revokes all Fulcrum shares for `thread_id`. Fail-closed: if Fulcrum does
    /// not confirm within `timeout`, drops the persistent manager connection so
    /// Fulcrum clears every Allowance immediately, then attempts a clean reconnect.
    pub fn revoke_thread_shares(&mut self, thread_id: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let had_conn = self.conn.is_some();
        let attempt = |mgr: &mut Self| -> Result<(), SocketCreateError> {
            let conn = mgr.ensure_connected(deadline).map_err(SocketCreateError::Transport)?;
            conn.raw
                .send(
                    conn.manager_id,
                    crowbar_agent_manager_v1::Request::RevokeThreadShares {
                        thread_id: thread_id.to_string(),
                    },
                    deadline,
                )
                .map_err(|e| SocketCreateError::Transport(format!("revoke_thread_shares send failed: {e}")))?;
            Self::sync_manager_conn(conn, deadline)
        };
        let ok = match attempt(self) {
            Ok(()) => true,
            Err(SocketCreateError::Transport(_)) if had_conn && Instant::now() < deadline => {
                self.drop_connection();
                attempt(self).is_ok()
            }
            Err(_) => false,
        };
        if !ok {
            self.drop_connection();
            self.try_connect(Duration::from_millis(250));
        }
        ok
    }

    fn create_socket_inner(
        conn: &mut ManagerConn,
        thread_id: &str,
        deadline: Instant,
    ) -> Result<(u32, PathBuf), SocketCreateError> {
        let obj_id = conn.raw.alloc_id();
        conn.raw
            .send(
                conn.manager_id,
                crowbar_agent_manager_v1::Request::CreateThreadSocket {
                    id: NewId(obj_id),
                    thread_id: thread_id.to_string(),
                },
                deadline,
            )
            .map_err(|e| SocketCreateError::Transport(format!("Failed to request thread Wayland socket: {e}")))?;
        loop {
            let Some(msg) = conn
                .raw
                .next_event(deadline)
                .map_err(|e| SocketCreateError::Transport(format!("Failed waiting for thread Wayland socket: {e}")))?
            else {
                // Clean up the server-side object/listener in case Fulcrum finishes
                // creating the socket after our deadline, preventing slot leaks.
                Self::destroy_dead_socket_object(conn, obj_id);
                return Err(SocketCreateError::Refused(
                    "Timed out waiting for Fulcrum to create thread Wayland socket".to_string(),
                ));
            };
            if msg.header.object == obj_id {
                let mut reader = ArgReader::new(&msg.body, conn.raw.fds());
                let event = crowbar_thread_socket_v1::Event::decode(msg.header.opcode, &mut reader).map_err(|e| {
                    SocketCreateError::Transport(format!("Malformed thread socket reply from Fulcrum: {e}"))
                })?;
                match event {
                    crowbar_thread_socket_v1::Event::Ready { path } => {
                        return Ok((obj_id, PathBuf::from(path)));
                    }
                    crowbar_thread_socket_v1::Event::Failed { reason } => {
                        Self::destroy_dead_socket_object(conn, obj_id);
                        return Err(SocketCreateError::Refused(format!(
                            "Fulcrum refused to create thread Wayland socket: {reason}"
                        )));
                    }
                    crowbar_thread_socket_v1::Event::Closed => {
                        Self::destroy_dead_socket_object(conn, obj_id);
                        return Err(SocketCreateError::Refused(
                            "Fulcrum closed the thread Wayland socket before ready".to_string(),
                        ));
                    }
                }
            } else {
                Self::handle_manager_event(conn, msg);
            }
        }
    }

    /// Returns the Wayland socket path for `thread_id`, creating it on Fulcrum
    /// if this thread does not yet hold one.
    pub fn ensure_thread_socket(&mut self, thread_id: &str, timeout: Duration) -> Result<PathBuf, String> {
        let deadline = Instant::now() + timeout;
        let had_conn = self.conn.is_some();
        match self.ensure_thread_socket_once(thread_id, deadline) {
            Ok(path) => Ok(path),
            Err(SocketCreateError::Transport(err)) if had_conn && Instant::now() < deadline => {
                // Retry once after dropping a stale/broken connection (e.g. Fulcrum restarted).
                // Never drop `self.conn` on a protocol refusal or timeout, because dropping the
                // manager connection closes every active thread's socket on Fulcrum.
                self.drop_connection();
                self.ensure_thread_socket_once(thread_id, deadline).map_err(|_| err)
            }
            Err(err) => Err(err.into_message()),
        }
    }

    fn ensure_thread_socket_once(&mut self, thread_id: &str, deadline: Instant) -> Result<PathBuf, SocketCreateError> {
        let conn = self.ensure_connected(deadline).map_err(SocketCreateError::Transport)?;
        if let Err(e) = Self::drain_closed_events(conn) {
            return Err(SocketCreateError::Transport(format!(
                "Fulcrum Wayland manager connection closed: {e}"
            )));
        }
        if let Some(existing) = conn.threads.get(thread_id) {
            if existing.path.exists() {
                return Ok(existing.path.clone());
            }
            conn.threads.remove(thread_id);
        }
        let (obj_id, path) = Self::create_socket_inner(conn, thread_id, deadline)?;
        conn.threads.insert(
            thread_id.to_string(),
            LiveThreadSocket {
                object_id: obj_id,
                path: path.clone(),
            },
        );
        Ok(path)
    }

    /// Returns the currently live Wayland socket path for `thread_id`, if any,
    /// without creating or destroying it (used to drop cached capture sessions
    /// on harness resets or cancelled captures).
    pub fn thread_socket_path(&self, thread_id: &str) -> Option<PathBuf> {
        self.conn.as_ref()?.threads.get(thread_id).map(|sock| sock.path.clone())
    }

    /// Destroys the thread's Wayland socket on Fulcrum (called when a thread is
    /// archived, deleted, or its harness is torn down), returning the removed
    /// socket path so [`CaptureWorker`] can drop any cached capture sessions.
    pub fn destroy_thread_socket(&mut self, thread_id: &str) -> Option<PathBuf> {
        let conn = self.conn.as_mut()?;
        let sock = conn.threads.remove(thread_id)?;
        let path = sock.path;
        let deadline = Instant::now() + Duration::from_millis(200);
        if conn
            .raw
            .send(sock.object_id, crowbar_thread_socket_v1::Request::Destroy, deadline)
            .is_err()
        {
            self.drop_connection();
        }
        Some(path)
    }

    /// Creates a short-lived Wayland socket bound to a pending share key (such
    /// as `"pending:..."` before `bind_share`) that must be released with
    /// [`Self::destroy_ephemeral_socket`].
    pub fn create_ephemeral_socket(&mut self, key: &str, timeout: Duration) -> Result<(u32, PathBuf), String> {
        let deadline = Instant::now() + timeout;
        let had_conn = self.conn.is_some();
        match self.create_ephemeral_socket_once(key, deadline) {
            Ok(res) => Ok(res),
            Err(SocketCreateError::Transport(err)) if had_conn && Instant::now() < deadline => {
                self.drop_connection();
                self.create_ephemeral_socket_once(key, deadline).map_err(|_| err)
            }
            Err(err) => Err(err.into_message()),
        }
    }

    fn create_ephemeral_socket_once(
        &mut self,
        key: &str,
        deadline: Instant,
    ) -> Result<(u32, PathBuf), SocketCreateError> {
        let conn = self.ensure_connected(deadline).map_err(SocketCreateError::Transport)?;
        if let Err(e) = Self::drain_closed_events(conn) {
            return Err(SocketCreateError::Transport(format!(
                "Fulcrum Wayland manager connection closed: {e}"
            )));
        }
        let (obj_id, path) = Self::create_socket_inner(conn, key, deadline)?;
        conn.ephemeral.insert(obj_id, path.clone());
        Ok((obj_id, path))
    }

    pub fn destroy_ephemeral_socket(&mut self, object_id: u32) {
        let Some(conn) = self.conn.as_mut() else {
            return;
        };
        if conn.ephemeral.remove(&object_id).is_none() {
            return;
        }
        let deadline = Instant::now() + Duration::from_millis(200);
        if conn
            .raw
            .send(object_id, crowbar_thread_socket_v1::Request::Destroy, deadline)
            .is_err()
        {
            self.drop_connection();
        }
    }

    pub fn shutdown(&mut self) {
        self.conn = None;
    }

    /// What Fulcrum has told the tree bridge since this was last asked.
    pub fn take_tree_events(&mut self) -> Vec<TreeBridgeEvent> {
        self.conn
            .as_mut()
            .map(|c| c.tree_events.drain(..).collect())
            .unwrap_or_default()
    }

    /// Gives Fulcrum what the bridge has: a window's tree, or a change to it,
    /// or that none can be read.
    pub fn send_tree_output(&mut self, output: &crate::tree::bridge::Output, timeout: Duration) -> Result<(), String> {
        use crate::tree::bridge::Output;
        let Some(conn) = self.conn.as_mut() else {
            return Err("Lever has no connection to Fulcrum".into());
        };
        let Some(bridge) = conn.tree_bridge_id else {
            return Err("Fulcrum offers no tree bridge".into());
        };
        let deadline = Instant::now() + timeout;
        let sent = match output {
            Output::Unavailable { window_id, message } => conn.raw.send(
                bridge,
                crowbar_agent_tree_bridge_v1::Request::Unavailable {
                    window_id: window_id.clone(),
                    message: message.clone(),
                },
                deadline,
            ),
            Output::Give {
                window_id,
                nodes,
                removes,
                focus,
                replace,
            } => {
                let id = conn.raw.alloc_id();
                let sent = (|| {
                    let started = conn.raw.send(
                        bridge,
                        crowbar_agent_tree_bridge_v1::Request::Update {
                            id: NewId(id),
                            window_id: window_id.clone(),
                        },
                        deadline,
                    );
                    // Only an update Fulcrum will get is followed, or withdrawn:
                    // one that was never queued names no object of Fulcrum's.
                    if matches!(started, Ok(()) | Err(WireError::Timeout(_))) {
                        conn.tree_updates.insert(id, (window_id.clone(), *replace));
                    }
                    started?;
                    if *replace {
                        conn.raw
                            .send(id, crowbar_agent_tree_update_v1::Request::Replace, deadline)?;
                    }
                    for remove in removes {
                        conn.raw.send(
                            id,
                            crowbar_agent_tree_update_v1::Request::Remove { id: *remove },
                            deadline,
                        )?;
                    }
                    for node in nodes {
                        conn.raw.send(
                            id,
                            crowbar_agent_tree_update_v1::Request::Node {
                                id: node.id,
                                parent: node.parent,
                                index: node.index,
                                role: node.role.clone(),
                                name: node.name.clone(),
                                value: node.value.clone(),
                                states: node.states,
                                actions: node.actions,
                                x: node.x,
                                y: node.y,
                                width: node.width,
                                height: node.height,
                            },
                            deadline,
                        )?;
                    }
                    conn.raw.send(
                        id,
                        crowbar_agent_tree_update_v1::Request::Commit { focus: *focus },
                        deadline,
                    )
                })();
                // A change that did not go whole is withdrawn, so Fulcrum does
                // not hold it open.
                if sent.is_err() && conn.tree_updates.remove(&id).is_some() {
                    let _ = conn.raw.send(
                        id,
                        crowbar_agent_tree_update_v1::Request::Destroy,
                        Instant::now() + Duration::from_millis(50),
                    );
                }
                sent
            }
        };
        sent.map_err(|e| format!("Could not give Fulcrum a tree: {e}"))
    }
}

/// How long a context watcher waits before it tries again to connect to a
/// thread socket whose accept queue is full.
const CONTEXT_CONNECT_RETRY_INTERVAL: Duration = Duration::from_millis(10);

/// Non-blocking `crowbar_agent_context_v1` watcher connected to one thread's
/// dedicated Fulcrum Wayland socket. Only receives desktop context events for
/// windows that Fulcrum makes visible to that thread (never the Agent's
/// surface, shell layers, or another thread's hidden windows).
pub struct ThreadContextWatcher {
    socket_path: PathBuf,
    raw: RawWayland,
    context_id: u32,
    context: ContextCache,
}

impl ThreadContextWatcher {
    /// Connects to a thread's Wayland socket, binds `crowbar_agent_context_v1`,
    /// and waits for the initial desktop context snapshot (`done`) within
    /// `timeout`.
    pub fn connect(socket_path: &Path, timeout: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + timeout;
        // Lever's loop makes this connection, so it never waits for room in
        // the socket's accept queue beyond `timeout`: a Fulcrum that takes no
        // connection would otherwise hold every thread, and Stop with them.
        let mut raw = loop {
            match RawWayland::connect_nonblocking(socket_path, deadline) {
                Ok(raw) => break raw,
                Err(WireError::Connection(ConnectionError::Io(ref err)))
                    if err.kind() == std::io::ErrorKind::WouldBlock && Instant::now() < deadline =>
                {
                    std::thread::sleep(
                        CONTEXT_CONNECT_RETRY_INTERVAL.min(deadline.saturating_duration_since(Instant::now())),
                    );
                }
                Err(e) => return Err(format!("Could not connect to thread Wayland socket: {e}")),
            }
        };
        let sync_id = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
            deadline,
        )
        .map_err(|e| format!("Thread Wayland handshake failed: {e}"))?;
        loop {
            let Some(msg) = raw
                .next_event(deadline)
                .map_err(|e| format!("Thread Wayland handshake failed: {e}"))?
            else {
                return Err("Timed out during thread Wayland handshake".to_string());
            };
            if msg.header.object == sync_id {
                break;
            }
        }
        let context_id = raw
            .bind_global(crowbar_agent_context_v1::NAME, 1, deadline)
            .map_err(|e| format!("Thread Wayland socket did not offer crowbar_agent_context_v1: {e}"))?;
        let mut context = ContextCache::default();
        let init_sync = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(init_sync),
            },
            deadline,
        )
        .map_err(|e| format!("Thread context sync failed: {e}"))?;
        loop {
            let Some(msg) = raw
                .next_event(deadline)
                .map_err(|e| format!("Thread context snapshot failed: {e}"))?
            else {
                return Err("Timed out waiting for initial thread desktop context".to_string());
            };
            if msg.header.object == context_id {
                let mut reader = ArgReader::new(&msg.body, raw.fds());
                if let Ok(ev) = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader) {
                    context.apply(ev);
                }
            } else if msg.header.object == init_sync {
                break;
            }
        }
        // `ContextCache` already ignores the initial snapshot before its first
        // `Done`, so any events queued in `context` arrived strictly after the
        // initial snapshot and must be kept for `drain_events()`.
        Ok(Self {
            socket_path: socket_path.to_path_buf(),
            raw,
            context_id,
            context,
        })
    }

    pub fn raw_fd(&self) -> RawFd {
        self.raw.raw_fd()
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket_path
    }

    /// Non-blockingly drains queued desktop context events on this thread's
    /// Wayland socket and returns any window open/close transitions.
    pub fn drain_events(&mut self) -> Result<Vec<WindowEvent>, String> {
        let messages = self
            .raw
            .drain_available()
            .map_err(|e| format!("Thread context watcher closed: {e}"))?;
        for msg in messages {
            if msg.header.object == self.context_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(ev) = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader) {
                    self.context.apply(ev);
                }
            }
        }
        if self.raw.is_peer_closed() {
            return Err("Thread context watcher peer closed".to_string());
        }
        Ok(self.context.take_window_events())
    }
}

/// Which surface or output to capture on a thread's Wayland socket.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum CaptureTarget {
    Window { id: String },
    Display { name: String },
}

/// Metadata returned when Fulcrum's damage says a target has not changed since
/// this thread's last capture of it (ADR 0047, #538).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnchangedCapture {
    pub kind: String,
    pub target: String,
    pub app_id: Option<String>,
    pub title: Option<String>,
}

/// Outcome of a Wayland capture request: either a newly encoded image or a
/// confirmation from Fulcrum's damage that the target has not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    Captured(CapturePayload),
    Unchanged(UnchangedCapture),
}

/// Logical crop rectangle for `zoom`, mapped against the window's logical size
/// onto native physical pixels before `MAX_CAPTURE_EDGE` downscaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LogicalCrop {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub logical_width: u32,
    pub logical_height: u32,
}

/// Unencoded frame read from Fulcrum's SHM buffer over `ext-image-copy-capture-v1`.
#[derive(Debug, Clone)]
pub struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub pixels: Vec<u8>,
    pub title: Option<String>,
    pub app_id: Option<String>,
}

/// Scaled and encoded capture frame ready for MCP or prompt delivery.
#[derive(Debug, Clone)]
pub struct EncodedCapture {
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub bytes: usize,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WaylandCaptureError {
    /// Target window was omitted from `ext_foreign_toplevel_list_v1`
    /// (either unshared, locked, not visible, or does not exist).
    NotListed,
    /// Target `wl_output` was not offered on the thread's socket.
    OutputNotFound,
    /// Fulcrum stopped the capture session (unshared, locked, or target vanished).
    SessionStopped,
    /// Protocol, I/O, or timeout error.
    Failed(String),
}

fn normalize_window_id(id: &str) -> String {
    let trimmed = id.trim();
    if let Some(hex) = trimmed.strip_prefix("0x").or_else(|| trimmed.strip_prefix("0X"))
        && let Ok(val) = u64::from_str_radix(hex, 16)
    {
        return format!("0x{val:x}");
    }
    trimmed.to_string()
}

#[derive(Default)]
struct ToplevelEntry {
    identifier: Option<String>,
    title: Option<String>,
    app_id: Option<String>,
    done: bool,
    closed: bool,
}

const MAX_CACHED_SESSIONS_PER_SOCKET: usize = 8;
const MAX_CACHED_SESSIONS_TOTAL: usize = 16;
const DEFAULT_CAPTURE_PACE_GUARD: Duration = Duration::from_millis(25);
const MAX_CAPTURE_PACE_GUARD: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct CacheKey {
    socket_path: PathBuf,
    target: CaptureTarget,
}

impl CacheKey {
    fn new(socket_path: &Path, target: &CaptureTarget) -> Self {
        let normalized = match target {
            CaptureTarget::Window { id } => CaptureTarget::Window {
                id: normalize_window_id(id),
            },
            CaptureTarget::Display { name } => CaptureTarget::Display { name: name.clone() },
        };
        Self {
            socket_path: socket_path.to_path_buf(),
            target: normalized,
        }
    }
}

enum SessionFrameOutcome {
    Captured(RawFrame),
    Unchanged {
        title: Option<String>,
        app_id: Option<String>,
    },
}

/// Live `ext-image-copy-capture-v1` session kept open by [`CaptureWorker`] so
/// Fulcrum's own damage tracking can report when a window or display has not
/// changed since this thread's last capture (#538).
struct CachedCaptureSession {
    raw: RawWayland,
    shm_id: u32,
    source_id: u32,
    session_id: u32,
    list_id: Option<u32>,
    handle_id: Option<u32>,
    /// Bound `wl_output` objects kept live (`obj_id -> (version, refresh_mhz)`)
    /// so `wl_output.mode` refresh-rate changes update `pace_guard` dynamically.
    outputs: BTreeMap<u32, (u32, i32)>,
    /// `wl_output` global names known when this session opened; a newly
    /// advertised `wl_output` invalidates the session so we rebind outputs.
    known_output_globals: Vec<u32>,
    width: u32,
    height: u32,
    formats: Vec<u32>,
    title: Option<String>,
    app_id: Option<String>,
    last_capture_at: Instant,
    pace_guard: Duration,
    last_used: Instant,
    /// Frame object destroyed after a `sync.Done` unchanged probe; if Fulcrum
    /// emitted `Ready` on it before processing `frame.Destroy`, drop this
    /// session on the next capture so we do not miss that damage.
    discarded_frame_id: Option<u32>,
}

impl CachedCaptureSession {
    fn destroy(mut self) {
        let deadline = Instant::now() + Duration::from_millis(50);
        let _ = self.raw.send(
            self.session_id,
            ext_image_copy_capture_session_v1::Request::Destroy,
            deadline,
        );
        let _ = self
            .raw
            .send(self.source_id, ext_image_capture_source_v1::Request::Destroy, deadline);
        if let Some(handle_id) = self.handle_id {
            let _ = self
                .raw
                .send(handle_id, ext_foreign_toplevel_handle_v1::Request::Destroy, deadline);
        }
        if let Some(list_id) = self.list_id {
            let _ = self
                .raw
                .send(list_id, ext_foreign_toplevel_list_v1::Request::Destroy, deadline);
        }
        for (oid, (ver, _)) in self.outputs {
            if ver >= 3 {
                let _ = self.raw.send(oid, wl_output::Request::Release, deadline);
            }
        }
    }

    fn recompute_pace_guard(&mut self) {
        let slowest_refresh = self
            .outputs
            .values()
            .map(|(_, refresh)| *refresh)
            .filter(|&r| r > 0)
            .min()
            .unwrap_or(0);
        self.pace_guard = pace_guard_from_refresh_mhz(slowest_refresh);
    }

    fn has_new_output_global(&self) -> bool {
        self.raw
            .globals
            .iter()
            .any(|g| g.interface == wl_output::NAME && !self.known_output_globals.contains(&g.name))
    }

    /// Updates `pace_guard` when a bound `wl_output` changes its current mode.
    fn handle_output_event(&mut self, obj: u32, opcode: u16, body: &[u8]) {
        if let Some((_, refresh_slot)) = self.outputs.get_mut(&obj) {
            let mut reader = ArgReader::new(body, self.raw.fds());
            if let Ok(wl_output::Event::Mode { flags, refresh, .. }) = wl_output::Event::decode(opcode, &mut reader)
                && flags & wl_output::mode::CURRENT != 0
            {
                *refresh_slot = refresh;
                self.recompute_pace_guard();
            }
        }
    }

    /// Drains any queued events on the cached session before starting a new
    /// capture probe. Returns `Err(SessionStopped)` if the session was stopped,
    /// its toplevel closed, the peer disconnected, or a discarded probe frame
    /// raced with a real `Ready` event.
    fn drain_buffered(&mut self) -> Result<(), WaylandCaptureError> {
        if self.raw.is_peer_closed() {
            return Err(WaylandCaptureError::SessionStopped);
        }
        let events = self
            .raw
            .drain_available()
            .map_err(|_| WaylandCaptureError::SessionStopped)?;
        if self.has_new_output_global() {
            return Err(WaylandCaptureError::SessionStopped);
        }
        for msg in events {
            let obj = msg.header.object;
            if obj == self.session_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(event) = ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader) {
                    match event {
                        ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                            self.width = width;
                            self.height = height;
                        }
                        ext_image_copy_capture_session_v1::Event::ShmFormat { format } => {
                            if !self.formats.contains(&format) {
                                self.formats.push(format);
                            }
                        }
                        ext_image_copy_capture_session_v1::Event::Stopped => {
                            return Err(WaylandCaptureError::SessionStopped);
                        }
                        _ => {}
                    }
                }
            } else if self.handle_id == Some(obj) {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(event) = ext_foreign_toplevel_handle_v1::Event::decode(msg.header.opcode, &mut reader) {
                    match event {
                        ext_foreign_toplevel_handle_v1::Event::Title { title } => self.title = Some(title),
                        ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => self.app_id = Some(app_id),
                        ext_foreign_toplevel_handle_v1::Event::Closed => {
                            return Err(WaylandCaptureError::SessionStopped);
                        }
                        _ => {}
                    }
                }
            } else if self.discarded_frame_id == Some(obj) {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(ext_image_copy_capture_frame_v1::Event::Ready) =
                    ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
                {
                    return Err(WaylandCaptureError::SessionStopped);
                }
            } else {
                self.handle_output_event(obj, msg.header.opcode, &msg.body);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct CaptureSessionCache {
    sessions: HashMap<CacheKey, CachedCaptureSession>,
}

impl CaptureSessionCache {
    fn take(&mut self, key: &CacheKey) -> Option<CachedCaptureSession> {
        self.sessions.remove(key)
    }

    fn remove_and_destroy(&mut self, key: &CacheKey) {
        if let Some(session) = self.sessions.remove(key) {
            session.destroy();
        }
    }

    fn insert(&mut self, key: CacheKey, session: CachedCaptureSession) {
        if let Some(prev) = self.sessions.insert(key.clone(), session) {
            prev.destroy();
        }
        self.enforce_limits(&key.socket_path);
    }

    fn enforce_limits(&mut self, socket_path: &Path) {
        while self.sessions.keys().filter(|k| k.socket_path == socket_path).count() > MAX_CACHED_SESSIONS_PER_SOCKET {
            let oldest = self
                .sessions
                .iter()
                .filter(|(k, _)| k.socket_path == socket_path)
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.remove_and_destroy(&k);
            } else {
                break;
            }
        }
        while self.sessions.len() > MAX_CACHED_SESSIONS_TOTAL {
            let oldest = self
                .sessions
                .iter()
                .min_by_key(|(_, s)| s.last_used)
                .map(|(k, _)| k.clone());
            if let Some(k) = oldest {
                self.remove_and_destroy(&k);
            } else {
                break;
            }
        }
    }

    fn drop_socket(&mut self, socket_path: &Path) {
        let keys: Vec<CacheKey> = self
            .sessions
            .keys()
            .filter(|k| k.socket_path == socket_path)
            .cloned()
            .collect();
        for key in keys {
            self.remove_and_destroy(&key);
        }
    }

    fn clear(&mut self) {
        for (_, session) in self.sessions.drain() {
            session.destroy();
        }
    }
}

fn pace_guard_from_refresh_mhz(refresh_mhz: i32) -> Duration {
    if refresh_mhz <= 0 {
        return DEFAULT_CAPTURE_PACE_GUARD;
    }
    let period = Duration::from_nanos(1_000_000_000_000 / refresh_mhz as u64);
    let guarded = period.saturating_add(Duration::from_millis(5));
    guarded.clamp(DEFAULT_CAPTURE_PACE_GUARD, MAX_CAPTURE_PACE_GUARD)
}

fn open_capture_session(
    socket_path: &Path,
    target: &CaptureTarget,
    deadline: Instant,
) -> Result<CachedCaptureSession, WaylandCaptureError> {
    let mut raw = RawWayland::connect(socket_path, deadline).map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

    // Initial registry roundtrip.
    let sync_id = raw.alloc_id();
    raw.send(
        DISPLAY_ID,
        wl_display::Request::Sync {
            callback: NewId(sync_id),
        },
        deadline,
    )
    .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?
        else {
            return Err(WaylandCaptureError::Failed(
                "Timed out waiting for thread socket registry".to_string(),
            ));
        };
        if msg.header.object == sync_id {
            break;
        }
    }

    let shm_id = raw
        .bind_global(wl_shm::NAME, 1, deadline)
        .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
    let capture_mgr_id = raw
        .bind_global(ext_image_copy_capture_manager_v1::NAME, 1, deadline)
        .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

    let (source_id, list_id, handle_id, bound_outputs, captured_title, captured_app_id, pace_guard) = match target {
        CaptureTarget::Window { id } => {
            let list_id = raw
                .bind_global(ext_foreign_toplevel_list_v1::NAME, 1, deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            let src_mgr_id = raw
                .bind_global(ext_foreign_toplevel_image_capture_source_manager_v1::NAME, 1, deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            // Also inspect advertised outputs so the pacing guard respects slow
            // displays (e.g. 24-30 Hz) instead of probing inside Fulcrum's
            // refresh pacing window.
            let output_globals: Vec<Global> = raw
                .globals
                .iter()
                .filter(|g| g.interface == wl_output::NAME)
                .cloned()
                .collect();
            let mut outputs: BTreeMap<u32, (u32, i32)> = BTreeMap::new(); // obj_id -> (bound_version, refresh_mhz)
            for g in output_globals {
                let oid = raw.alloc_id();
                let ver = g.version.min(4);
                raw.send(
                    raw.registry_id,
                    wl_registry::Request::Bind {
                        name: g.name,
                        id: DynamicNewId {
                            interface: g.interface,
                            version: ver,
                            id: oid,
                        },
                    },
                    deadline,
                )
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
                outputs.insert(oid, (ver, 0));
            }

            let list_sync = raw.alloc_id();
            raw.send(
                DISPLAY_ID,
                wl_display::Request::Sync {
                    callback: NewId(list_sync),
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

            let mut handles: BTreeMap<u32, ToplevelEntry> = BTreeMap::new();
            loop {
                let Some(msg) = raw
                    .next_event(deadline)
                    .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?
                else {
                    return Err(WaylandCaptureError::Failed(
                        "Timed out waiting for toplevel list".to_string(),
                    ));
                };
                if msg.header.object == list_sync {
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader);
                    break;
                }
                if msg.header.object == list_id {
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    if let Ok(ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel }) =
                        ext_foreign_toplevel_list_v1::Event::decode(msg.header.opcode, &mut reader)
                    {
                        handles.insert(toplevel.0, ToplevelEntry::default());
                    }
                } else if let Some(entry) = handles.get_mut(&msg.header.object) {
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    if let Ok(event) = ext_foreign_toplevel_handle_v1::Event::decode(msg.header.opcode, &mut reader) {
                        match event {
                            ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => {
                                entry.identifier = Some(identifier);
                            }
                            ext_foreign_toplevel_handle_v1::Event::Title { title } => {
                                entry.title = Some(title);
                            }
                            ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                                entry.app_id = Some(app_id);
                            }
                            ext_foreign_toplevel_handle_v1::Event::Done => entry.done = true,
                            ext_foreign_toplevel_handle_v1::Event::Closed => entry.closed = true,
                        }
                    }
                } else if let Some(out_entry) = outputs.get_mut(&msg.header.object) {
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    if let Ok(wl_output::Event::Mode { flags, refresh, .. }) =
                        wl_output::Event::decode(msg.header.opcode, &mut reader)
                        && flags & wl_output::mode::CURRENT != 0
                    {
                        out_entry.1 = refresh;
                    }
                }
            }

            let slowest_refresh = outputs
                .values()
                .map(|(_, refresh)| *refresh)
                .filter(|&r| r > 0)
                .min()
                .unwrap_or(0);

            let wanted = normalize_window_id(id);
            let Some((&handle_id, entry)) = handles.iter().find(|(_, e)| {
                !e.closed
                    && e.done
                    && e.identifier
                        .as_deref()
                        .is_some_and(|ident| normalize_window_id(ident) == wanted)
            }) else {
                return Err(WaylandCaptureError::NotListed);
            };
            let title = entry.title.clone();
            let app_id = entry.app_id.clone();
            let source_id = raw.alloc_id();
            raw.send(
                src_mgr_id,
                ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                    source: NewId(source_id),
                    toplevel_handle: ObjectId(handle_id),
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            // Stop (without destroying) the toplevel list and destroy every
            // non-target handle so idle cached connections do not accumulate
            // unrelated window events while the retained target handle still
            // receives live Title/AppId updates until session teardown (Fulcrum
            // stops sending Title/AppId on orphaned handles of a destroyed list).
            let _ = raw.send(list_id, ext_foreign_toplevel_list_v1::Request::Stop, deadline);
            for other_handle in handles.into_keys().filter(|&hid| hid != handle_id) {
                let _ = raw.send(other_handle, ext_foreign_toplevel_handle_v1::Request::Destroy, deadline);
            }
            (
                source_id,
                Some(list_id),
                Some(handle_id),
                outputs,
                title,
                app_id,
                pace_guard_from_refresh_mhz(slowest_refresh),
            )
        }
        CaptureTarget::Display { name } => {
            let src_mgr_id = raw
                .bind_global(ext_output_image_capture_source_manager_v1::NAME, 1, deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            let output_globals: Vec<Global> = raw
                .globals
                .iter()
                .filter(|g| g.interface == wl_output::NAME)
                .cloned()
                .collect();
            let mut outputs: BTreeMap<u32, (String, u32, i32)> = BTreeMap::new();
            for g in output_globals {
                let id = raw.alloc_id();
                let ver = g.version.min(4);
                raw.send(
                    raw.registry_id,
                    wl_registry::Request::Bind {
                        name: g.name,
                        id: DynamicNewId {
                            interface: g.interface,
                            version: ver,
                            id,
                        },
                    },
                    deadline,
                )
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
                outputs.insert(id, (String::new(), ver, 0));
            }
            let out_sync = raw.alloc_id();
            raw.send(
                DISPLAY_ID,
                wl_display::Request::Sync {
                    callback: NewId(out_sync),
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            loop {
                let Some(msg) = raw
                    .next_event(deadline)
                    .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?
                else {
                    return Err(WaylandCaptureError::Failed("Timed out waiting for outputs".to_string()));
                };
                if msg.header.object == out_sync {
                    break;
                }
                if let Some(entry) = outputs.get_mut(&msg.header.object) {
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    if let Ok(event) = wl_output::Event::decode(msg.header.opcode, &mut reader) {
                        match event {
                            wl_output::Event::Name { name: out_name } => entry.0 = out_name,
                            wl_output::Event::Mode { flags, refresh, .. } if flags & wl_output::mode::CURRENT != 0 => {
                                entry.2 = refresh;
                            }
                            _ => {}
                        }
                    }
                }
            }
            let Some((&output_id, (_, target_ver, refresh))) = outputs.iter().find(|(_, (n, _, _))| n.as_str() == name)
            else {
                return Err(WaylandCaptureError::OutputNotFound);
            };
            let target_ver = *target_ver;
            let refresh = *refresh;
            let source_id = raw.alloc_id();
            raw.send(
                src_mgr_id,
                ext_output_image_capture_source_manager_v1::Request::CreateSource {
                    source: NewId(source_id),
                    output: ObjectId(output_id),
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            for (oid, (_, ver, _)) in outputs {
                if oid != output_id && ver >= 3 {
                    let _ = raw.send(oid, wl_output::Request::Release, deadline);
                }
            }
            let mut bound_outputs = BTreeMap::new();
            bound_outputs.insert(output_id, (target_ver, refresh));
            (
                source_id,
                None,
                None,
                bound_outputs,
                None,
                None,
                pace_guard_from_refresh_mhz(refresh),
            )
        }
    };

    let session_id = raw.alloc_id();
    raw.send(
        capture_mgr_id,
        ext_image_copy_capture_manager_v1::Request::CreateSession {
            session: NewId(session_id),
            source: ObjectId(source_id),
            options: 0,
        },
        deadline,
    )
    .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

    let mut width = 0u32;
    let mut height = 0u32;
    let mut formats = Vec::new();
    loop {
        let Some(msg) = raw
            .next_event(deadline)
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?
        else {
            return Err(WaylandCaptureError::Failed(
                "Timed out waiting for capture session constraints".to_string(),
            ));
        };
        if msg.header.object == session_id {
            let mut reader = ArgReader::new(&msg.body, raw.fds());
            let event = ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader)
                .map_err(|e| WaylandCaptureError::Failed(format!("Malformed session event: {e}")))?;
            match event {
                ext_image_copy_capture_session_v1::Event::BufferSize { width: w, height: h } => {
                    width = w;
                    height = h;
                }
                ext_image_copy_capture_session_v1::Event::ShmFormat { format } => formats.push(format),
                ext_image_copy_capture_session_v1::Event::Done => break,
                ext_image_copy_capture_session_v1::Event::Stopped => return Err(WaylandCaptureError::SessionStopped),
                ext_image_copy_capture_session_v1::Event::DmabufDevice { .. }
                | ext_image_copy_capture_session_v1::Event::DmabufFormat { .. } => {}
            }
        }
    }

    let known_output_globals: Vec<u32> = raw
        .globals
        .iter()
        .filter(|g| g.interface == wl_output::NAME)
        .map(|g| g.name)
        .collect();
    let now = Instant::now();
    Ok(CachedCaptureSession {
        raw,
        shm_id,
        source_id,
        session_id,
        list_id,
        handle_id,
        outputs: bound_outputs,
        known_output_globals,
        width,
        height,
        formats,
        title: captured_title,
        app_id: captured_app_id,
        last_capture_at: now,
        pace_guard,
        last_used: now,
        discarded_frame_id: None,
    })
}

/// Captures one frame on `session`, returning `(outcome, reusable)`.
/// When `reusable` is `false`, cleanup (`Destroy` sends or trailing `sync`
/// drain) did not complete cleanly, so the caller MUST destroy the session
/// instead of returning it to the cache (preventing `DUPLICATE_FRAME` errors).
fn capture_frame_on_session(
    session: &mut CachedCaptureSession,
    probe_unchanged: bool,
    deadline: Instant,
) -> Result<(SessionFrameOutcome, bool), WaylandCaptureError> {
    if probe_unchanged {
        session.drain_buffered()?;
        let due = session.last_capture_at + session.pace_guard;
        let now = Instant::now();
        if now < due {
            if due >= deadline {
                return Err(WaylandCaptureError::Failed(
                    "Timed out waiting for capture pacing window".to_string(),
                ));
            }
            std::thread::sleep(due - now);
        }
    }

    // Retry once if the source resized between session creation / last frame and capture (`BUFFER_CONSTRAINTS`).
    for attempt in 0..2 {
        let format = if session.formats.contains(&wl_shm::format::ARGB8888) {
            wl_shm::format::ARGB8888
        } else if session.formats.contains(&wl_shm::format::XRGB8888) {
            wl_shm::format::XRGB8888
        } else {
            return Err(WaylandCaptureError::Failed(
                "Fulcrum offered no supported SHM capture format".to_string(),
            ));
        };
        if session.width == 0 || session.height == 0 {
            return Err(WaylandCaptureError::Failed(
                "Capture session reported zero size".to_string(),
            ));
        }
        let width = session.width;
        let height = session.height;
        let stride = width
            .checked_mul(4)
            .ok_or_else(|| WaylandCaptureError::Failed("Capture stride overflow".to_string()))?;
        let byte_len = (stride as usize)
            .checked_mul(height as usize)
            .filter(|&n| n > 0 && n <= MAX_RAW_CAPTURE_BYTES)
            .ok_or_else(|| WaylandCaptureError::Failed("Capture buffer exceeds safe size limit".to_string()))?;
        let pool_size = i32::try_from(byte_len)
            .map_err(|_| WaylandCaptureError::Failed("Capture buffer size exceeds SHM pool limit".to_string()))?;

        let fd = memfd_create("crowbar-lever-capture", MemfdFlags::CLOEXEC)
            .map_err(|e| WaylandCaptureError::Failed(format!("memfd_create failed: {e}")))?;
        ftruncate(&fd, byte_len as u64).map_err(|e| WaylandCaptureError::Failed(format!("ftruncate failed: {e}")))?;
        let pool_fd = fd
            .try_clone()
            .map_err(|e| WaylandCaptureError::Failed(format!("fd clone failed: {e}")))?;

        let pool_id = session.raw.alloc_id();
        session
            .raw
            .send(
                session.shm_id,
                wl_shm::Request::CreatePool {
                    id: NewId(pool_id),
                    fd: pool_fd,
                    size: pool_size,
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        let buffer_id = session.raw.alloc_id();
        session
            .raw
            .send(
                pool_id,
                wl_shm_pool::Request::CreateBuffer {
                    id: NewId(buffer_id),
                    offset: 0,
                    width: width as i32,
                    height: height as i32,
                    stride: stride as i32,
                    format,
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        let frame_id = session.raw.alloc_id();
        session
            .raw
            .send(
                session.session_id,
                ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame_id) },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        session
            .raw
            .send(
                frame_id,
                ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                    buffer: ObjectId(buffer_id),
                },
                deadline,
            )
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        session
            .raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Capture, deadline)
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

        // When probing an already-captured session, send a trailing `wl_display.sync`.
        // Fulcrum renders changed frames synchronously before dispatching `sync`,
        // and parks unchanged frames without replying, so `sync.Done` arriving before
        // `frame.Ready` proves the source has not changed since our last capture.
        let sync_id = if probe_unchanged {
            let sid = session.raw.alloc_id();
            session
                .raw
                .send(DISPLAY_ID, wl_display::Request::Sync { callback: NewId(sid) }, deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            Some(sid)
        } else {
            None
        };

        let mut sync_seen = false;
        let mut retry_constraints = false;
        let mut frame_result: Option<Result<SessionFrameOutcome, WaylandCaptureError>> = None;
        while frame_result.is_none() && !retry_constraints {
            let Some(msg) = session
                .raw
                .next_event(deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?
            else {
                frame_result = Some(Err(WaylandCaptureError::Failed(
                    "Timed out waiting for capture frame".to_string(),
                )));
                break;
            };
            if session.has_new_output_global() {
                frame_result = Some(Err(WaylandCaptureError::SessionStopped));
                break;
            }
            let obj = msg.header.object;
            if sync_id == Some(obj) {
                let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader);
                sync_seen = true;
                session.last_used = Instant::now();
                session.discarded_frame_id = Some(frame_id);
                frame_result = Some(Ok(SessionFrameOutcome::Unchanged {
                    title: session.title.clone(),
                    app_id: session.app_id.clone(),
                }));
            } else if obj == frame_id {
                let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                let event = ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| WaylandCaptureError::Failed(format!("Malformed frame event: {e}")))?;
                match event {
                    ext_image_copy_capture_frame_v1::Event::Ready => {
                        let mut pixels = vec![0u8; byte_len];
                        let mut offset = 0usize;
                        while offset < byte_len {
                            let n = pread(&fd, &mut pixels[offset..], offset as u64)
                                .map_err(|e| WaylandCaptureError::Failed(format!("Failed reading capture SHM: {e}")))?;
                            if n == 0 {
                                break;
                            }
                            offset += n;
                        }
                        let now = Instant::now();
                        session.last_capture_at = now;
                        session.last_used = now;
                        session.discarded_frame_id = None;
                        frame_result = Some(Ok(SessionFrameOutcome::Captured(RawFrame {
                            width,
                            height,
                            format,
                            pixels,
                            title: session.title.clone(),
                            app_id: session.app_id.clone(),
                        })));
                    }
                    ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                        if reason == ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS && attempt == 0
                        {
                            retry_constraints = true;
                        } else if reason == ext_image_copy_capture_frame_v1::failure_reason::STOPPED {
                            frame_result = Some(Err(WaylandCaptureError::SessionStopped));
                        } else {
                            frame_result = Some(Err(WaylandCaptureError::Failed(format!(
                                "Fulcrum capture frame failed (reason {reason})"
                            ))));
                        }
                    }
                    ext_image_copy_capture_frame_v1::Event::Transform { .. }
                    | ext_image_copy_capture_frame_v1::Event::Damage { .. }
                    | ext_image_copy_capture_frame_v1::Event::PresentationTime { .. } => {}
                }
            } else if session.discarded_frame_id == Some(obj) {
                // If Fulcrum rendered into a previously discarded probe frame before
                // processing its `Destroy`, it updated `session.damage` for pixels we
                // threw away. Drop the session so the caller opens a fresh one and
                // captures that change rather than reporting a false `Unchanged`.
                let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                if let Ok(ext_image_copy_capture_frame_v1::Event::Ready) =
                    ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
                {
                    frame_result = Some(Err(WaylandCaptureError::SessionStopped));
                }
            } else if obj == session.session_id {
                let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                if let Ok(event) = ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader) {
                    match event {
                        ext_image_copy_capture_session_v1::Event::BufferSize { width: w, height: h } => {
                            session.width = w;
                            session.height = h;
                        }
                        ext_image_copy_capture_session_v1::Event::ShmFormat { format: fmt } => {
                            if !session.formats.contains(&fmt) {
                                session.formats.push(fmt);
                            }
                        }
                        ext_image_copy_capture_session_v1::Event::Stopped => {
                            frame_result = Some(Err(WaylandCaptureError::SessionStopped));
                        }
                        _ => {}
                    }
                }
            } else if session.handle_id == Some(obj) {
                let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                if let Ok(event) = ext_foreign_toplevel_handle_v1::Event::decode(msg.header.opcode, &mut reader) {
                    match event {
                        ext_foreign_toplevel_handle_v1::Event::Title { title } => session.title = Some(title),
                        ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => session.app_id = Some(app_id),
                        ext_foreign_toplevel_handle_v1::Event::Closed => {
                            frame_result = Some(Err(WaylandCaptureError::SessionStopped));
                        }
                        _ => {}
                    }
                }
            } else {
                session.handle_output_event(obj, msg.header.opcode, &msg.body);
            }
        }

        let mut reusable = session
            .raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Destroy, deadline)
            .is_ok();
        reusable &= session
            .raw
            .send(buffer_id, wl_buffer::Request::Destroy, deadline)
            .is_ok();
        reusable &= session
            .raw
            .send(pool_id, wl_shm_pool::Request::Destroy, deadline)
            .is_ok();

        // Drain the trailing `wl_display.sync` reply whenever we plan to keep
        // this session alive (either after a captured frame or before a
        // `BUFFER_CONSTRAINTS` retry so updated constraints are applied).
        let keep_session = retry_constraints || matches!(frame_result, Some(Ok(_)));
        if let Some(sid) = sync_id
            && !sync_seen
            && keep_session
            && reusable
        {
            loop {
                match session.raw.next_event(deadline) {
                    Ok(Some(msg)) => {
                        let obj = msg.header.object;
                        if obj == sid {
                            let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                            let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader);
                            sync_seen = true;
                            break;
                        } else if session.discarded_frame_id == Some(obj) {
                            let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                            if let Ok(ext_image_copy_capture_frame_v1::Event::Ready) =
                                ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
                            {
                                reusable = false;
                                if retry_constraints {
                                    return Err(WaylandCaptureError::SessionStopped);
                                }
                                break;
                            }
                        } else if obj == session.session_id {
                            let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                            if let Ok(event) =
                                ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader)
                            {
                                match event {
                                    ext_image_copy_capture_session_v1::Event::BufferSize { width: w, height: h } => {
                                        session.width = w;
                                        session.height = h;
                                    }
                                    ext_image_copy_capture_session_v1::Event::ShmFormat { format: fmt } => {
                                        if !session.formats.contains(&fmt) {
                                            session.formats.push(fmt);
                                        }
                                    }
                                    ext_image_copy_capture_session_v1::Event::Stopped => {
                                        reusable = false;
                                        if retry_constraints {
                                            return Err(WaylandCaptureError::SessionStopped);
                                        }
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                        } else if session.handle_id == Some(obj) {
                            let mut reader = ArgReader::new(&msg.body, session.raw.fds());
                            if let Ok(event) =
                                ext_foreign_toplevel_handle_v1::Event::decode(msg.header.opcode, &mut reader)
                            {
                                match event {
                                    ext_foreign_toplevel_handle_v1::Event::Title { title } => {
                                        session.title = Some(title)
                                    }
                                    ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                                        session.app_id = Some(app_id)
                                    }
                                    ext_foreign_toplevel_handle_v1::Event::Closed => {
                                        reusable = false;
                                        if retry_constraints {
                                            return Err(WaylandCaptureError::SessionStopped);
                                        }
                                        break;
                                    }
                                    _ => {}
                                }
                            }
                        } else {
                            session.handle_output_event(obj, msg.header.opcode, &msg.body);
                        }
                        if session.has_new_output_global() {
                            reusable = false;
                            if retry_constraints {
                                return Err(WaylandCaptureError::SessionStopped);
                            }
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        reusable = false;
                        break;
                    }
                }
            }
            if !sync_seen {
                reusable = false;
            }
        }

        if let Some(res) = frame_result {
            return res.map(|outcome| (outcome, reusable));
        }
        if retry_constraints && !reusable {
            return Err(WaylandCaptureError::SessionStopped);
        }
    }

    Err(WaylandCaptureError::Failed(
        "Capture frame failed after buffer constraint retry".to_string(),
    ))
}

/// Captures one native-resolution frame from `socket_path` using
/// `ext-image-copy-capture-v1`. Runs cleanly on any worker thread.
pub fn capture_frame_on_socket(
    socket_path: &Path,
    target: &CaptureTarget,
    timeout: Duration,
) -> Result<RawFrame, WaylandCaptureError> {
    let deadline = Instant::now() + timeout;
    let mut session = open_capture_session(socket_path, target, deadline)?;
    let res = capture_frame_on_session(&mut session, false, deadline);
    session.destroy();
    match res?.0 {
        SessionFrameOutcome::Captured(frame) => Ok(frame),
        SessionFrameOutcome::Unchanged { .. } => Err(WaylandCaptureError::Failed(
            "One-shot capture unexpectedly reported unchanged".to_string(),
        )),
    }
}

/// Converts a raw Wayland SHM capture frame (`ARGB8888` premultiplied or
/// `XRGB8888`) into straight `RGBA8`, optionally crops a logical `zoom` region
/// at native resolution, proportionally downscales to at most
/// [`MAX_CAPTURE_EDGE`] (1920px) on the longest edge, strips the alpha channel
/// when every pixel is opaque, encodes lossless PNG up to
/// [`CAPTURE_LOSSLESS_BUDGET_BYTES`] (512 KiB), and falls back to lossy JPEG
/// (quality 80) only when still above the budget.
pub fn encode_capture_frame(frame: &RawFrame, crop: Option<LogicalCrop>) -> Result<EncodedCapture, String> {
    encode_capture_frame_with_budget(frame, crop, CAPTURE_LOSSLESS_BUDGET_BYTES)
}

/// Same as [`encode_capture_frame`] with an explicit lossless PNG byte budget
/// (used by tests to exercise both sides of the budget deterministically).
pub fn encode_capture_frame_with_budget(
    frame: &RawFrame,
    crop: Option<LogicalCrop>,
    budget_bytes: usize,
) -> Result<EncodedCapture, String> {
    let expected = (frame.width as usize)
        .checked_mul(frame.height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| "Capture dimensions overflow".to_string())?;
    if frame.width == 0 || frame.height == 0 || frame.pixels.len() < expected {
        return Err("Capture frame buffer is incomplete".to_string());
    }

    let (crop_x, crop_y, crop_w, crop_h) = if let Some(c) = crop {
        if c.x < 0
            || c.y < 0
            || c.width <= 0
            || c.height <= 0
            || c.logical_width == 0
            || c.logical_height == 0
            || (c.x as i64) + (c.width as i64) > c.logical_width as i64
            || (c.y as i64) + (c.height as i64) > c.logical_height as i64
        {
            return Err("Requested zoom region is outside the window bounds.".to_string());
        }
        let sx = frame.width as f64 / c.logical_width as f64;
        let sy = frame.height as f64 / c.logical_height as f64;
        let x0 = ((c.x as f64 * sx).floor() as u32).min(frame.width.saturating_sub(1));
        let y0 = ((c.y as f64 * sy).floor() as u32).min(frame.height.saturating_sub(1));
        let x1 = (((i64::from(c.x) + i64::from(c.width)) as f64 * sx).ceil() as u32)
            .clamp(x0.saturating_add(1), frame.width);
        let y1 = (((i64::from(c.y) + i64::from(c.height)) as f64 * sy).ceil() as u32)
            .clamp(y0.saturating_add(1), frame.height);
        (x0, y0, x1 - x0, y1 - y0)
    } else {
        (0, 0, frame.width, frame.height)
    };

    let is_xrgb = frame.format == wl_shm::format::XRGB8888;
    let src_stride = frame.width as usize * 4;
    let mut rgba = Vec::with_capacity((crop_w as usize) * (crop_h as usize) * 4);
    for row in crop_y..crop_y + crop_h {
        let row_start = row as usize * src_stride + crop_x as usize * 4;
        let row_slice = &frame.pixels[row_start..row_start + crop_w as usize * 4];
        for px in row_slice.as_chunks::<4>().0 {
            let b = px[0];
            let g = px[1];
            let r = px[2];
            if is_xrgb {
                rgba.extend_from_slice(&[r, g, b, 255]);
            } else {
                let a = px[3];
                if a == 255 {
                    rgba.extend_from_slice(&[r, g, b, 255]);
                } else if a == 0 {
                    rgba.extend_from_slice(&[0, 0, 0, 0]);
                } else {
                    let a32 = u32::from(a);
                    let half = a32 / 2;
                    let ur = ((u32::from(r) * 255 + half) / a32).min(255) as u8;
                    let ug = ((u32::from(g) * 255 + half) / a32).min(255) as u8;
                    let ub = ((u32::from(b) * 255 + half) / a32).min(255) as u8;
                    rgba.extend_from_slice(&[ur, ug, ub, a]);
                }
            }
        }
    }

    let (out_w, out_h, out_rgba) = downscale_rgba_if_needed(crop_w, crop_h, rgba, MAX_CAPTURE_EDGE);
    let (mime, image_bytes) = encode_image_budgeted(out_w, out_h, &out_rgba, budget_bytes)?;
    let bytes = image_bytes.len();
    let data_base64 = encode_base64(&image_bytes);
    Ok(EncodedCapture {
        width: out_w,
        height: out_h,
        mime: mime.to_string(),
        bytes,
        data_base64,
    })
}

fn downscale_rgba_if_needed(src_w: u32, src_h: u32, src: Vec<u8>, max_edge: u32) -> (u32, u32, Vec<u8>) {
    let longest = src_w.max(src_h);
    if longest <= max_edge {
        return (src_w, src_h, src);
    }
    let scale = f64::from(max_edge) / f64::from(longest);
    let dst_w = ((f64::from(src_w) * scale).round() as u32).clamp(1, max_edge);
    let dst_h = ((f64::from(src_h) * scale).round() as u32).clamp(1, max_edge);
    let mut dst = vec![0u8; (dst_w as usize) * (dst_h as usize) * 4];
    let x_ratio = f64::from(src_w) / f64::from(dst_w);
    let y_ratio = f64::from(src_h) / f64::from(dst_h);
    let max_sx = src_w - 1;
    let max_sy = src_h - 1;

    for dy in 0..dst_h {
        let sy_f = (f64::from(dy) + 0.5) * y_ratio - 0.5;
        let sy0 = (sy_f.floor().max(0.0) as u32).min(max_sy);
        let sy1 = (sy0 + 1).min(max_sy);
        let fy = (sy_f - f64::from(sy0)).clamp(0.0, 1.0);
        let row0 = sy0 as usize * src_w as usize * 4;
        let row1 = sy1 as usize * src_w as usize * 4;

        for dx in 0..dst_w {
            let sx_f = (f64::from(dx) + 0.5) * x_ratio - 0.5;
            let sx0 = (sx_f.floor().max(0.0) as u32).min(max_sx);
            let sx1 = (sx0 + 1).min(max_sx);
            let fx = (sx_f - f64::from(sx0)).clamp(0.0, 1.0);

            let i00 = row0 + sx0 as usize * 4;
            let i10 = row0 + sx1 as usize * 4;
            let i01 = row1 + sx0 as usize * 4;
            let i11 = row1 + sx1 as usize * 4;
            let dst_i = (dy as usize * dst_w as usize + dx as usize) * 4;

            let w00 = (1.0 - fx) * (1.0 - fy);
            let w10 = fx * (1.0 - fy);
            let w01 = (1.0 - fx) * fy;
            let w11 = fx * fy;

            for c in 0..4 {
                let v = f64::from(src[i00 + c]) * w00
                    + f64::from(src[i10 + c]) * w10
                    + f64::from(src[i01 + c]) * w01
                    + f64::from(src[i11 + c]) * w11;
                dst[dst_i + c] = v.round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    (dst_w, dst_h, dst)
}

fn encode_png_with(
    width: u32,
    height: u32,
    pixels: &[u8],
    color: png::ColorType,
    compression: png::Compression,
    filter: png::Filter,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(color);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(compression);
        encoder.set_filter(filter);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG header encoding failed: {e}"))?;
        writer
            .write_image_data(pixels)
            .map_err(|e| format!("PNG image encoding failed: {e}"))?;
    }
    Ok(out)
}

fn pack_opaque_rgb(rgba: &[u8]) -> Vec<u8> {
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[0..3]);
    }
    rgb
}

/// Flattens straight RGBA onto CrowbarOS's dark canvas (`#080d12`) for lossy
/// JPEG fallback when a transparent capture exceeds the lossless budget.
fn flatten_rgba_to_rgb(rgba: &[u8]) -> Vec<u8> {
    const BG_R: u32 = 0x08;
    const BG_G: u32 = 0x0d;
    const BG_B: u32 = 0x12;
    let mut rgb = Vec::with_capacity((rgba.len() / 4) * 3);
    for px in rgba.as_chunks::<4>().0 {
        let a = u32::from(px[3]);
        if a == 255 {
            rgb.extend_from_slice(&px[0..3]);
        } else if a == 0 {
            rgb.extend_from_slice(&[BG_R as u8, BG_G as u8, BG_B as u8]);
        } else {
            let inv = 255 - a;
            let r = ((u32::from(px[0]) * a + BG_R * inv + 127) / 255) as u8;
            let g = ((u32::from(px[1]) * a + BG_G * inv + 127) / 255) as u8;
            let b = ((u32::from(px[2]) * a + BG_B * inv + 127) / 255) as u8;
            rgb.extend_from_slice(&[r, g, b]);
        }
    }
    rgb
}

fn encode_jpeg(width: u32, height: u32, rgb: &[u8], quality: u8) -> Result<Vec<u8>, String> {
    let w = u16::try_from(width).map_err(|_| format!("Capture width {width} exceeds JPEG limit"))?;
    let h = u16::try_from(height).map_err(|_| format!("Capture height {height} exceeds JPEG limit"))?;
    let mut out = Vec::new();
    let mut encoder = jpeg_encoder::Encoder::new(&mut out, quality);
    encoder.set_sampling_factor(jpeg_encoder::SamplingFactor::R_4_2_0);
    encoder
        .encode(rgb, w, h, jpeg_encoder::ColorType::Rgb)
        .map_err(|e| format!("JPEG image encoding failed: {e}"))?;
    Ok(out)
}

/// Encodes `rgba` as lossless PNG (3-channel RGB when every pixel is opaque,
/// 4-channel RGBA when any pixel has alpha < 255), trying balanced adaptive
/// PNG compression if fast PNG exceeds `budget_bytes`, and switching to lossy
/// JPEG (`image/jpeg`, quality 80) only when lossless PNG still exceeds
/// `budget_bytes`.
fn encode_image_budgeted(
    width: u32,
    height: u32,
    rgba: &[u8],
    budget_bytes: usize,
) -> Result<(&'static str, Vec<u8>), String> {
    let is_opaque = rgba.as_chunks::<4>().0.iter().all(|px| px[3] == 255);
    let rgb_owned;
    let (color, png_pixels): (png::ColorType, &[u8]) = if is_opaque {
        rgb_owned = pack_opaque_rgb(rgba);
        (png::ColorType::Rgb, &rgb_owned)
    } else {
        rgb_owned = Vec::new();
        (png::ColorType::Rgba, rgba)
    };

    let mut png_bytes = encode_png_with(
        width,
        height,
        png_pixels,
        color,
        png::Compression::Fast,
        png::Filter::Sub,
    )?;
    if png_bytes.len() > budget_bytes {
        let balanced = encode_png_with(
            width,
            height,
            png_pixels,
            color,
            png::Compression::Balanced,
            png::Filter::Adaptive,
        )?;
        if balanced.len() < png_bytes.len() {
            png_bytes = balanced;
        }
    }

    if png_bytes.len() <= budget_bytes {
        if png_bytes.len() > MAX_CAPTURE_IMAGE_BYTES {
            return Err(format!(
                "Encoded capture PNG exceeds {} byte limit ({} bytes).",
                MAX_CAPTURE_IMAGE_BYTES,
                png_bytes.len()
            ));
        }
        return Ok(("image/png", png_bytes));
    }

    let jpeg_rgb = if is_opaque {
        rgb_owned
    } else {
        flatten_rgba_to_rgb(rgba)
    };
    let jpeg_bytes = encode_jpeg(width, height, &jpeg_rgb, CAPTURE_JPEG_QUALITY)?;
    if jpeg_bytes.len() >= png_bytes.len() && png_bytes.len() <= MAX_CAPTURE_IMAGE_BYTES {
        return Ok(("image/png", png_bytes));
    }
    if jpeg_bytes.len() > MAX_CAPTURE_IMAGE_BYTES {
        return Err(format!(
            "Encoded capture JPEG exceeds {} byte limit ({} bytes).",
            MAX_CAPTURE_IMAGE_BYTES,
            jpeg_bytes.len()
        ));
    }
    Ok(("image/jpeg", jpeg_bytes))
}

fn encode_base64(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
        out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
        out.push(TABLE[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = (u32::from(*a)) << 16;
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = (u32::from(*a) << 16) | (u32::from(*b) << 8);
            out.push(TABLE[((n >> 18) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 12) & 0x3f) as usize] as char);
            out.push(TABLE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

/// How [`CaptureWorker`] uses cached `ext-image-copy-capture-v1` sessions for
/// Fulcrum damage tracking (#538).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DamageMode {
    /// Open a one-shot session, capture one frame, and destroy it without
    /// touching cached sessions (used for `zoom` crops and ephemeral sockets).
    OneShot,
    /// Always capture and deliver a fresh frame, resetting any cached session
    /// for `(socket_path, target)` to establish a new damage baseline (used for
    /// explicit `send` attachments, `answer-share` approvals, and `fresh: true`).
    FreshBaseline,
    /// Reuse an open session when present and return [`CaptureOutcome::Unchanged`]
    /// if Fulcrum's damage says nothing changed since this thread's last capture.
    ReuseIfUnchanged,
}

/// One capture item executed by [`CaptureWorker`] off Lever's poll loop.
#[derive(Debug, Clone)]
pub struct CaptureSpec {
    pub socket_path: PathBuf,
    pub alias_socket_path: Option<PathBuf>,
    pub target: CaptureTarget,
    pub crop: Option<LogicalCrop>,
    pub timeout: Duration,
    /// Optional metadata from Fulcrum's desktop snapshot (used to populate
    /// `logical_width`/`logical_height`/`scale` and classify `NotListed` /
    /// `SessionStopped` into `Locked` vs `NotFound` vs `NotShared`).
    pub snapshot: Option<DesktopContext>,
    pub damage_mode: DamageMode,
    /// The thread the capture is taken for. A window that thread opened is
    /// its own to see with no share, locked or not, so a refusal there is
    /// never classified as `NotShared` or `Locked`.
    pub thread: Option<String>,
}

/// Outcome of one [`CaptureSpec`], classified into Lever's [`FulcrumError`].
#[derive(Debug)]
pub struct CaptureSpecResult {
    pub result: Result<CaptureOutcome, FulcrumError>,
}

struct WorkerJob {
    id: u64,
    specs: Vec<CaptureSpec>,
}

enum WorkerCommand {
    Run(WorkerJob),
    DropSocket(PathBuf),
    ClearAll,
}

/// Completed batch returned by [`CaptureWorker::drain`].
pub struct CaptureCompletion {
    pub id: u64,
    pub results: Vec<CaptureSpecResult>,
}

/// Executes Wayland captures, cropping, downscaling, and PNG/JPEG encoding on a
/// dedicated background thread and wakes Lever's `poll(2)` loop through a
/// non-blocking pipe.
pub struct CaptureWorker {
    tx: Option<mpsc::Sender<WorkerCommand>>,
    done: Arc<Mutex<VecDeque<CaptureCompletion>>>,
    wake_read: OwnedFd,
    next_id: AtomicU64,
    thread: Option<JoinHandle<()>>,
}

impl CaptureWorker {
    pub fn start() -> Result<Self, String> {
        let (wake_read, wake_write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)
            .map_err(|e| format!("capture wake pipe failed: {e}"))?;
        let (tx, rx) = mpsc::channel::<WorkerCommand>();
        let done: Arc<Mutex<VecDeque<CaptureCompletion>>> = Arc::new(Mutex::new(VecDeque::new()));
        let done_bg = Arc::clone(&done);
        let thread = std::thread::Builder::new()
            .name("lever-capture".to_string())
            .spawn(move || {
                let mut cache = CaptureSessionCache::default();
                while let Ok(cmd) = rx.recv() {
                    match cmd {
                        WorkerCommand::Run(job) => {
                            let mut results = Vec::with_capacity(job.specs.len());
                            for spec in job.specs {
                                let res = run_capture_spec(&spec, &mut cache);
                                let failed = res.is_err();
                                results.push(CaptureSpecResult { result: res });
                                if failed {
                                    break;
                                }
                            }
                            if let Ok(mut queue) = done_bg.lock() {
                                queue.push_back(CaptureCompletion { id: job.id, results });
                            }
                            let _ = write(&wake_write, &[1u8]);
                        }
                        WorkerCommand::DropSocket(path) => cache.drop_socket(&path),
                        WorkerCommand::ClearAll => cache.clear(),
                    }
                }
                cache.clear();
            })
            .map_err(|e| format!("failed to spawn capture worker thread: {e}"))?;
        Ok(Self {
            tx: Some(tx),
            done,
            wake_read,
            next_id: AtomicU64::new(1),
            thread: Some(thread),
        })
    }

    pub fn fd(&self) -> RawFd {
        self.wake_read.as_raw_fd()
    }

    pub fn submit(&self, specs: Vec<CaptureSpec>) -> Option<u64> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        self.tx
            .as_ref()?
            .send(WorkerCommand::Run(WorkerJob { id, specs }))
            .ok()?;
        Some(id)
    }

    pub fn drop_socket(&self, socket_path: PathBuf) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(WorkerCommand::DropSocket(socket_path));
        }
    }

    pub fn clear_sessions(&self) {
        if let Some(tx) = self.tx.as_ref() {
            let _ = tx.send(WorkerCommand::ClearAll);
        }
    }

    pub fn drain(&self) -> Vec<CaptureCompletion> {
        let mut buf = [0u8; 64];
        loop {
            match read(&self.wake_read, &mut buf) {
                Ok(0) | Err(_) => break,
                Ok(_) => {}
            }
        }
        let mut queue = self.done.lock().unwrap_or_else(|p| p.into_inner());
        queue.drain(..).collect()
    }
}

impl Drop for CaptureWorker {
    fn drop(&mut self) {
        self.tx.take();
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Classifies a capture Fulcrum refused, from the desktop snapshot taken
/// before it. A window `thread` opened needs no share and stays its own to
/// capture while the desktop is locked, so a refusal there means it went.
pub(crate) fn classify_capture_refusal(
    target: &CaptureTarget,
    snapshot: Option<&DesktopContext>,
    thread: Option<&str>,
) -> FulcrumError {
    if let Some(ctx) = snapshot {
        if let Some(own) = owned_window_refusal(target, ctx, thread) {
            return own;
        }
        if ctx.locked {
            return FulcrumError::Locked;
        }
        match target {
            CaptureTarget::Window { id } => {
                let norm = normalize_window_id(id);
                match ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm) {
                    None => {
                        return FulcrumError::NotFound(format!("No open window with ID {id}."));
                    }
                    Some(win) => {
                        if win.rect.as_ref().is_some_and(|r| r.width <= 0 || r.height <= 0) {
                            return FulcrumError::NotVisible("Window has no visible area.".to_string());
                        }
                    }
                }
            }
            CaptureTarget::Display { name } => {
                if !ctx.displays.iter().any(|d| d.name == *name) {
                    return FulcrumError::NotFound(format!("No connected display named {name}."));
                }
            }
        }
    }
    FulcrumError::NotShared
}

/// The refusal for a window `thread` opened, which no share and no lock
/// gates: it has gone, or has no area to capture. `None` for any other target.
pub(crate) fn owned_window_refusal(
    target: &CaptureTarget,
    ctx: &DesktopContext,
    thread: Option<&str>,
) -> Option<FulcrumError> {
    let (CaptureTarget::Window { id }, Some(thread)) = (target, thread) else {
        return None;
    };
    let norm = normalize_window_id(id);
    let win = ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm)?;
    if win.thread.as_deref() != Some(thread) {
        return None;
    }
    if win.rect.as_ref().is_some_and(|r| r.width <= 0 || r.height <= 0) {
        return Some(FulcrumError::NotVisible("Window has no visible area.".to_string()));
    }
    Some(FulcrumError::NotFound(format!(
        "The window this thread opened with ID {id} is no longer open."
    )))
}

/// Maximum capture edge in Fulcrum (`compositor/src/scene.rs:MAX_CAPTURE_EDGE`).
const MAX_FULCRUM_CAPTURE_EDGE: u64 = 4096;

/// The size of the image a capture of a window this size gives a harness:
/// Fulcrum's pixels, scaled to at most [`MAX_CAPTURE_EDGE`] on the longest
/// edge, as Lever's encoder scales them.
pub fn expected_capture_size(logical_w: u32, logical_h: u32, scale_120: u32) -> (u32, u32) {
    let (w, h) = expected_window_capture_pixel_size(logical_w, logical_h, scale_120);
    let longest = w.max(h);
    if longest <= MAX_CAPTURE_EDGE {
        return (w, h);
    }
    let scale = f64::from(MAX_CAPTURE_EDGE) / f64::from(longest);
    (
        ((f64::from(w) * scale).round() as u32).clamp(1, MAX_CAPTURE_EDGE),
        ((f64::from(h) * scale).round() as u32).clamp(1, MAX_CAPTURE_EDGE),
    )
}

/// Mirrors Fulcrum's `window_capture_pixel_size` to check whether a pre-capture
/// snapshot's logical window rect still matches the actual captured frame size.
fn expected_window_capture_pixel_size(logical_w: u32, logical_h: u32, scale_120: u32) -> (u32, u32) {
    let scale = u64::from(scale_120.max(1));
    let pix_w = ((u64::from(logical_w) * scale + 60) / 120).max(1);
    let pix_h = ((u64::from(logical_h) * scale + 60) / 120).max(1);
    let longest = pix_w.max(pix_h);
    if longest <= MAX_FULCRUM_CAPTURE_EDGE {
        (pix_w as u32, pix_h as u32)
    } else {
        let w = ((pix_w * MAX_FULCRUM_CAPTURE_EDGE) / longest).max(1);
        let h = ((pix_h * MAX_FULCRUM_CAPTURE_EDGE) / longest).max(1);
        (w as u32, h as u32)
    }
}

fn capture_with_cache(
    spec: &CaptureSpec,
    cache: &mut CaptureSessionCache,
) -> Result<SessionFrameOutcome, WaylandCaptureError> {
    if spec.damage_mode == DamageMode::OneShot {
        return capture_frame_on_socket(&spec.socket_path, &spec.target, spec.timeout)
            .map(SessionFrameOutcome::Captured);
    }

    let deadline = Instant::now() + spec.timeout;
    let key = CacheKey::new(&spec.socket_path, &spec.target);
    if spec.damage_mode == DamageMode::ReuseIfUnchanged {
        if let Some(mut session) = cache.take(&key) {
            match capture_frame_on_session(&mut session, true, deadline) {
                Ok((outcome, reusable)) => {
                    if reusable {
                        cache.insert(key, session);
                    } else {
                        session.destroy();
                    }
                    return Ok(outcome);
                }
                Err(WaylandCaptureError::SessionStopped) => {
                    // The cached session was stopped (unshared, locked, closed,
                    // re-shared, or raced with a discarded probe frame's `Ready`).
                    // Fall through to open a fresh session once.
                    session.destroy();
                }
                Err(err) => {
                    session.destroy();
                    return Err(err);
                }
            }
        }
    } else {
        cache.remove_and_destroy(&key);
    }

    let mut session = open_capture_session(&spec.socket_path, &spec.target, deadline)?;
    match capture_frame_on_session(&mut session, false, deadline) {
        Ok((outcome, reusable)) => {
            if reusable {
                cache.insert(key, session);
            } else {
                session.destroy();
            }
            Ok(outcome)
        }
        Err(err) => {
            session.destroy();
            Err(err)
        }
    }
}

fn run_capture_spec(spec: &CaptureSpec, cache: &mut CaptureSessionCache) -> Result<CaptureOutcome, FulcrumError> {
    let outcome = match capture_with_cache(spec, cache) {
        Ok(outcome) => outcome,
        Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped)
            if spec.alias_socket_path.is_some() =>
        {
            let alias_path = spec.alias_socket_path.as_ref().unwrap();
            match capture_frame_on_socket(alias_path, &spec.target, spec.timeout) {
                Ok(frame) => SessionFrameOutcome::Captured(frame),
                Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped) => {
                    return Err(classify_capture_refusal(
                        &spec.target,
                        spec.snapshot.as_ref(),
                        spec.thread.as_deref(),
                    ));
                }
                Err(WaylandCaptureError::OutputNotFound) => {
                    return Err(classify_capture_refusal(
                        &spec.target,
                        spec.snapshot.as_ref(),
                        spec.thread.as_deref(),
                    ));
                }
                Err(WaylandCaptureError::Failed(msg)) => return Err(FulcrumError::Unavailable(msg)),
            }
        }
        Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped) => {
            return Err(classify_capture_refusal(
                &spec.target,
                spec.snapshot.as_ref(),
                spec.thread.as_deref(),
            ));
        }
        Err(WaylandCaptureError::OutputNotFound) => {
            return Err(classify_capture_refusal(
                &spec.target,
                spec.snapshot.as_ref(),
                spec.thread.as_deref(),
            ));
        }
        Err(WaylandCaptureError::Failed(msg)) => return Err(FulcrumError::Unavailable(msg)),
    };

    let raw = match outcome {
        SessionFrameOutcome::Captured(frame) => frame,
        SessionFrameOutcome::Unchanged { title, app_id } => {
            return Ok(CaptureOutcome::Unchanged(match &spec.target {
                CaptureTarget::Window { id } => {
                    let norm = normalize_window_id(id);
                    let snap_win = spec
                        .snapshot
                        .as_ref()
                        .and_then(|ctx| ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm));
                    let app_id = app_id
                        .filter(|s| !s.is_empty())
                        .or_else(|| snap_win.map(|w| w.app_id.clone()).filter(|s| !s.is_empty()));
                    let title = title
                        .filter(|s| !s.is_empty())
                        .or_else(|| snap_win.map(|w| w.title.clone()).filter(|s| !s.is_empty()));
                    UnchangedCapture {
                        kind: "window".to_string(),
                        target: norm,
                        app_id,
                        title,
                    }
                }
                CaptureTarget::Display { name } => UnchangedCapture {
                    kind: "display".to_string(),
                    target: name.clone(),
                    app_id: None,
                    title: None,
                },
            }));
        }
    };

    let encoded = encode_capture_frame(&raw, spec.crop).map_err(|msg| {
        if msg.contains("outside the window bounds") {
            FulcrumError::InvalidRequest(msg)
        } else {
            FulcrumError::Unavailable(msg)
        }
    })?;

    match &spec.target {
        CaptureTarget::Window { id } => {
            let norm = normalize_window_id(id);
            let snap_win = spec
                .snapshot
                .as_ref()
                .and_then(|ctx| ctx.windows.iter().find(|w| normalize_window_id(&w.id) == norm));
            let scale = snap_win
                .and_then(|w| w.display.as_deref())
                .and_then(|dname| {
                    spec.snapshot
                        .as_ref()
                        .and_then(|ctx| ctx.displays.iter().find(|d| d.name == dname))
                })
                .map(|d| u32::try_from(d.scale).unwrap_or(120))
                .filter(|&s| s > 0)
                .unwrap_or(120);
            let snap_dims = snap_win
                .and_then(|w| w.rect.as_ref())
                .and_then(|r| Some((u32::try_from(r.width).ok()?, u32::try_from(r.height).ok()?)))
                .filter(|&(w, h)| w > 0 && h > 0);
            // Only reuse pre-capture snapshot logical dimensions when they match
            // the captured frame's native pixel dimensions; if the window resized
            // between the snapshot and the Wayland capture, derive logical
            // dimensions from the captured frame so input coordinate mapping stays
            // aligned with the delivered image.
            let (logical_width, logical_height) = match snap_dims {
                Some((sw, sh)) if expected_window_capture_pixel_size(sw, sh, scale) == (raw.width, raw.height) => {
                    (Some(sw), Some(sh))
                }
                _ => (
                    Some(((u64::from(raw.width) * 120 + u64::from(scale) / 2) / u64::from(scale)).max(1) as u32),
                    Some(((u64::from(raw.height) * 120 + u64::from(scale) / 2) / u64::from(scale)).max(1) as u32),
                ),
            };
            let app_id = raw
                .app_id
                .filter(|s| !s.is_empty())
                .or_else(|| snap_win.map(|w| w.app_id.clone()).filter(|s| !s.is_empty()));
            let title = raw
                .title
                .filter(|s| !s.is_empty())
                .or_else(|| snap_win.map(|w| w.title.clone()).filter(|s| !s.is_empty()));
            Ok(CaptureOutcome::Captured(CapturePayload {
                kind: "window".to_string(),
                target: norm,
                app_id,
                title,
                width: encoded.width,
                height: encoded.height,
                logical_width,
                logical_height,
                scale,
                mime: encoded.mime,
                bytes: encoded.bytes,
                data_base64: encoded.data_base64,
            }))
        }
        CaptureTarget::Display { name } => {
            let snap_disp = spec
                .snapshot
                .as_ref()
                .and_then(|ctx| ctx.displays.iter().find(|d| d.name == *name));
            let scale = snap_disp
                .and_then(|d| u32::try_from(d.scale).ok())
                .filter(|&v| v > 0)
                .unwrap_or(120);
            Ok(CaptureOutcome::Captured(CapturePayload {
                kind: "display".to_string(),
                target: name.clone(),
                app_id: None,
                title: None,
                width: encoded.width,
                height: encoded.height,
                logical_width: None,
                logical_height: None,
                scale,
                mime: encoded.mime,
                bytes: encoded.bytes,
                data_base64: encoded.data_base64,
            }))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fulcrum::decode_base64;
    use rustix::io::pwrite;
    use std::os::unix::net::UnixListener;

    fn context_window(id: &str, workspace: u32, thread: Option<&str>) -> crowbar_agent_context_v1::Event {
        crowbar_agent_context_v1::Event::Window {
            id: id.to_string(),
            app_id: "foot".to_string(),
            title: "t".to_string(),
            workspace,
            display: None,
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 0,
            y: 0,
            width: 800,
            height: 600,
            attention: 0,
            thread: thread.map(str::to_string),
        }
    }

    #[test]
    fn context_cache_reads_the_thread_that_opened_a_window() {
        let mut cache = ContextCache::default();
        cache.apply(context_window("0x7", 0, Some("t-1")));
        cache.apply(context_window("0x1", 1, None));
        cache.apply(context_window("0x2", 1, Some("")));
        let ctx = cache.to_desktop_context();
        let find = |id: &str| ctx.windows.iter().find(|w| w.id == id).unwrap().clone();
        assert_eq!(find("0x7").thread.as_deref(), Some("t-1"));
        assert!(find("0x7").in_agent_workspace());
        assert_eq!(find("0x1").thread, None);
        assert_eq!(find("0x2").thread, None, "an empty thread is no thread");
    }

    #[test]
    fn context_cache_computes_window_scale_from_overlapping_displays() {
        let mut cache = ContextCache::default();
        // 4K display at 2.0x (240/120) on the left: physical 3840x2160, logical 1920x1080 at x=0..1920.
        cache.apply(crowbar_agent_context_v1::Event::Display {
            name: "DP-1".into(),
            width: 3840,
            height: 2160,
            x: 0,
            y: 0,
            scale: 240,
        });
        // 1.25x (150/120) display to its right: physical 2560x1440, logical 2048x1152 at x=1920..3968.
        cache.apply(crowbar_agent_context_v1::Event::Display {
            name: "DP-2".into(),
            width: 2560,
            height: 1440,
            x: 1920,
            y: 0,
            scale: 150,
        });
        // Wholly on DP-2 at logical x=2000: must NOT falsely overlap DP-1's raw 3840 physical width.
        cache.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x1".into(),
            app_id: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: 1,
            display: Some("DP-2".into()),
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 2000,
            y: 100,
            width: 980,
            height: 720,
            attention: 0,
            thread: None,
        });
        // Straddling DP-1 (240) and DP-2 (150) -> max 240.
        cache.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x2".into(),
            app_id: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: 1,
            display: Some("DP-2".into()),
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 1500,
            y: 100,
            width: 980,
            height: 720,
            attention: 0,
            thread: None,
        });
        // Unshown Agent's workspace thread window: display is None, but Fulcrum's
        // outputs_for_surface enters it on the outputs its offscreen rect overlaps
        // (anchored on outputs[0] DP-1 at 240).
        cache.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x3".into(),
            app_id: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: 0,
            display: None,
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 0,
            y: 0,
            width: 980,
            height: 720,
            attention: 0,
            thread: Some("t-1".into()),
        });
        // Visited Agent's workspace window on DP-2: stays at DP-2's scale even if its rect overlaps x=1920.
        cache.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x4".into(),
            app_id: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: 0,
            display: Some("DP-2".into()),
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 1500,
            y: 100,
            width: 980,
            height: 720,
            attention: 0,
            thread: Some("t-2".into()),
        });
        // Thread-opened window moved by the person to workspace 1 straddling DP-1 and DP-2 -> max 240.
        cache.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x5".into(),
            app_id: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: 1,
            display: Some("DP-2".into()),
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 1500,
            y: 100,
            width: 980,
            height: 720,
            attention: 0,
            thread: Some("t-3".into()),
        });
        // Far off-screen window overlapping no display -> 120.
        cache.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x6".into(),
            app_id: "com.crowbaros.StudioSettings".into(),
            title: "Studio Settings".into(),
            workspace: 0,
            display: None,
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 5000,
            y: 5000,
            width: 980,
            height: 720,
            attention: 0,
            thread: Some("t-4".into()),
        });
        assert_eq!(cache.window_scale_120("0x1"), 150);
        assert_eq!(cache.window_scale_120("0x2"), 240);
        assert_eq!(cache.window_scale_120("0x3"), 240);
        assert_eq!(cache.window_scale_120("0x4"), 150);
        assert_eq!(cache.window_scale_120("0x5"), 240);
        assert_eq!(cache.window_scale_120("0x6"), 120);
        assert_eq!(cache.window_scale_120("0x99"), 120);
    }

    #[test]
    fn a_refusal_on_a_window_the_thread_opened_is_never_locked_or_not_shared() {
        let mut cache = ContextCache::default();
        cache.apply(context_window("0x7", 0, Some("t-1")));
        cache.apply(context_window("0x1", 1, None));
        let mut ctx = cache.to_desktop_context();
        ctx.locked = true;
        let own = CaptureTarget::Window { id: "0x7".to_string() };
        let person = CaptureTarget::Window { id: "0x1".to_string() };
        assert!(matches!(
            classify_capture_refusal(&own, Some(&ctx), Some("t-1")),
            FulcrumError::NotFound(_)
        ));
        assert_eq!(
            classify_capture_refusal(&own, Some(&ctx), Some("t-2")),
            FulcrumError::Locked
        );
        assert_eq!(
            classify_capture_refusal(&person, Some(&ctx), Some("t-1")),
            FulcrumError::Locked
        );
        ctx.locked = false;
        assert!(matches!(
            classify_capture_refusal(&own, Some(&ctx), Some("t-1")),
            FulcrumError::NotFound(_)
        ));
        assert_eq!(
            classify_capture_refusal(&own, Some(&ctx), Some("t-2")),
            FulcrumError::NotShared
        );
    }

    fn decode_png(bytes: &[u8]) -> (u32, u32, png::ColorType, Vec<u8>) {
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().expect("valid PNG header");
        let mut buf = vec![0u8; reader.output_buffer_size().expect("buffer size")];
        let info = reader.next_frame(&mut buf).expect("valid PNG frame");
        buf.truncate(info.buffer_size());
        (info.width, info.height, info.color_type, buf)
    }

    #[test]
    fn encode_capture_unpremultiplies_argb_handles_xrgb_and_scales_above_1920() {
        // 2560x1440 ARGB8888 premultiplied red at 50% alpha (r=128, g=0, b=0, a=128 -> unpremul r=255, a=128).
        let w = 2560u32;
        let h = 1440u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for px in pixels.as_chunks_mut::<4>().0 {
            px[0] = 0; // B
            px[1] = 0; // G
            px[2] = 128; // premul R
            px[3] = 128; // A
        }
        let frame = RawFrame {
            width: w,
            height: h,
            format: wl_shm::format::ARGB8888,
            pixels,
            title: Some("Big".into()),
            app_id: Some("editor".into()),
        };
        let encoded = encode_capture_frame(&frame, None).expect("encode 2560x1440");
        assert_eq!((encoded.width, encoded.height), (1920, 1080));
        assert_eq!(encoded.mime, "image/png");
        let png = decode_base64(&encoded.data_base64).expect("base64");
        assert_eq!(png.len(), encoded.bytes);
        let (dw, dh, color, rgba) = decode_png(&png);
        assert_eq!((dw, dh), (1920, 1080));
        assert_eq!(
            color,
            png::ColorType::Rgba,
            "transparent capture must keep alpha channel"
        );
        assert_eq!(&rgba[0..4], &[255, 0, 0, 128]);

        // XRGB8888 ignores garbage alpha byte and produces an opaque 3-channel RGB PNG.
        let xrgb = RawFrame {
            width: 4,
            height: 2,
            format: wl_shm::format::XRGB8888,
            pixels: [0x33, 0x22, 0x11, 0x00].repeat(8),
            title: None,
            app_id: None,
        };
        let enc_xrgb = encode_capture_frame(&xrgb, None).expect("encode XRGB8888");
        assert_eq!((enc_xrgb.width, enc_xrgb.height), (4, 2));
        assert_eq!(enc_xrgb.mime, "image/png");
        let (_, _, xcolor, xrgb_out) = decode_png(&decode_base64(&enc_xrgb.data_base64).unwrap());
        assert_eq!(xcolor, png::ColorType::Rgb, "opaque capture must omit alpha channel");
        assert_eq!(&xrgb_out[0..3], &[0x11, 0x22, 0x33]);
    }

    #[test]
    fn encode_capture_omits_alpha_when_opaque_and_keeps_alpha_when_transparent() {
        // ARGB8888 with every pixel opaque (alpha == 255) -> ColorType::Rgb (no alpha).
        let opaque_frame = RawFrame {
            width: 8,
            height: 8,
            format: wl_shm::format::ARGB8888,
            pixels: [0x10, 0x20, 0x30, 0xff].repeat(64),
            title: None,
            app_id: None,
        };
        let enc_opaque = encode_capture_frame(&opaque_frame, None).expect("encode opaque");
        assert_eq!(enc_opaque.mime, "image/png");
        let (w, h, color, data) = decode_png(&decode_base64(&enc_opaque.data_base64).unwrap());
        assert_eq!((w, h), (8, 8));
        assert_eq!(color, png::ColorType::Rgb);
        assert_eq!(data.len(), 8 * 8 * 3);
        assert_eq!(&data[0..3], &[0x30, 0x20, 0x10]);

        // Even a single translucent pixel keeps ColorType::Rgba.
        let mut semi_pixels = [0x10, 0x20, 0x30, 0xff].repeat(64);
        semi_pixels[3 * 4 + 3] = 0x80; // pixel 3 is semi-transparent
        semi_pixels[3 * 4 + 2] = 0x40; // premul R
        let semi_frame = RawFrame {
            width: 8,
            height: 8,
            format: wl_shm::format::ARGB8888,
            pixels: semi_pixels,
            title: None,
            app_id: None,
        };
        let enc_semi = encode_capture_frame(&semi_frame, None).expect("encode transparent");
        assert_eq!(enc_semi.mime, "image/png");
        let (_, _, semi_color, semi_data) = decode_png(&decode_base64(&enc_semi.data_base64).unwrap());
        assert_eq!(semi_color, png::ColorType::Rgba);
        assert_eq!(semi_data.len(), 8 * 8 * 4);
        assert_eq!(semi_data[3 * 4 + 3], 0x80);
    }

    #[test]
    fn encode_capture_uses_png_under_budget_and_lossy_jpeg_above_budget() {
        // Deterministic high-entropy pseudo-random image (1024x768) whose lossless
        // RGB PNG exceeds the real 512 KiB CAPTURE_LOSSLESS_BUDGET_BYTES, while a
        // clean 1024x768 UI-like striped image stays well below 512 KiB.
        let w = 1024u32;
        let h = 768u32;
        let mut ui_pixels = vec![0u8; (w * h * 4) as usize];
        for y in 0..h {
            let colour = if y < 32 {
                [0x1a, 0x14, 0x0e, 0xff]
            } else {
                [0x12, 0x0d, 0x08, 0xff]
            };
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                ui_pixels[i..i + 4].copy_from_slice(&colour);
            }
        }
        let ui_frame = RawFrame {
            width: w,
            height: h,
            format: wl_shm::format::ARGB8888,
            pixels: ui_pixels,
            title: None,
            app_id: None,
        };
        let enc_ui = encode_capture_frame(&ui_frame, None).expect("encode UI under budget");
        assert_eq!(enc_ui.mime, "image/png", "under-budget capture must stay PNG");
        assert!(enc_ui.bytes <= CAPTURE_LOSSLESS_BUDGET_BYTES);

        // High-entropy noise image: RGB PNG > 512 KiB -> switches to lossy JPEG.
        let mut noise_pixels = vec![0u8; (w * h * 4) as usize];
        let mut rng: u64 = 0x9e37_79b9_7f4a_7c15;
        for px in noise_pixels.as_chunks_mut::<4>().0 {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            px[0] = (rng & 0xff) as u8;
            px[1] = ((rng >> 8) & 0xff) as u8;
            px[2] = ((rng >> 16) & 0xff) as u8;
            px[3] = 0xff;
        }
        let noise_frame = RawFrame {
            width: w,
            height: h,
            format: wl_shm::format::ARGB8888,
            pixels: noise_pixels,
            title: None,
            app_id: None,
        };
        let enc_over = encode_capture_frame(&noise_frame, None).expect("encode over-budget capture");
        assert_eq!(
            enc_over.mime, "image/jpeg",
            "capture over 512 KiB lossless budget must switch to lossy JPEG"
        );
        let raw_jpeg = decode_base64(&enc_over.data_base64).expect("valid base64");
        assert_eq!(raw_jpeg.len(), enc_over.bytes);
        assert!(
            raw_jpeg.starts_with(&[0xff, 0xd8, 0xff]),
            "over-budget output must have a valid JPEG SOI header"
        );
        // Same noisy frame with an elevated budget stays lossless RGB PNG (never lossy under budget).
        let enc_high_budget =
            encode_capture_frame_with_budget(&noise_frame, None, 4 * 1024 * 1024).expect("high budget PNG");
        assert_eq!(enc_high_budget.mime, "image/png");
        assert!(enc_high_budget.bytes > CAPTURE_LOSSLESS_BUDGET_BYTES);
        assert!(
            enc_over.bytes < enc_high_budget.bytes / 2,
            "JPEG encoding ({} bytes) should be much smaller than lossless PNG ({} bytes)",
            enc_over.bytes,
            enc_high_budget.bytes
        );
        let (_, _, color, _) = decode_png(&decode_base64(&enc_high_budget.data_base64).unwrap());
        assert_eq!(color, png::ColorType::Rgb);

        // Transparent over-budget image flattens onto canvas and encodes as valid JPEG.
        let mut trans_noise = noise_frame.clone();
        trans_noise.pixels[3] = 0x80; // semi-transparent pixel
        trans_noise.pixels[7] = 0x00; // fully transparent pixel
        let enc_trans_over = encode_capture_frame(&trans_noise, None).expect("encode transparent over-budget");
        assert_eq!(enc_trans_over.mime, "image/jpeg");
        assert!(
            decode_base64(&enc_trans_over.data_base64)
                .unwrap()
                .starts_with(&[0xff, 0xd8, 0xff])
        );

        // Balanced adaptive PNG rescues a frame whose Fast+Sub PNG exceeds budget but Balanced+Adaptive fits.
        let mut grad_bgra = vec![0u8; (w * h * 4) as usize];
        let mut grad_rgb = Vec::with_capacity((w * h * 3) as usize);
        for y in 0..h {
            for x in 0..w {
                let i = ((y * w + x) * 4) as usize;
                let r = ((x * 3 + y * 5) & 0xff) as u8;
                let g = (((x * 7) ^ (y * 11)) & 0xff) as u8;
                let b = ((x.wrapping_mul(13).wrapping_add(y.wrapping_mul(17))) & 0xff) as u8;
                grad_bgra[i..i + 4].copy_from_slice(&[b, g, r, 0xff]);
                grad_rgb.extend_from_slice(&[r, g, b]);
            }
        }
        let fast_len = encode_png_with(
            w,
            h,
            &grad_rgb,
            png::ColorType::Rgb,
            png::Compression::Fast,
            png::Filter::Sub,
        )
        .unwrap()
        .len();
        let bal_len = encode_png_with(
            w,
            h,
            &grad_rgb,
            png::ColorType::Rgb,
            png::Compression::Balanced,
            png::Filter::Adaptive,
        )
        .unwrap()
        .len();
        assert!(
            bal_len < fast_len,
            "expected balanced PNG ({bal_len}) < fast PNG ({fast_len})"
        );
        let mid_budget = bal_len + (fast_len - bal_len) / 2;
        let grad_frame = RawFrame {
            width: w,
            height: h,
            format: wl_shm::format::ARGB8888,
            pixels: grad_bgra,
            title: None,
            app_id: None,
        };
        let rescued = encode_capture_frame_with_budget(&grad_frame, None, mid_budget).expect("balanced rescue");
        assert_eq!(
            rescued.mime, "image/png",
            "frame rescued by balanced adaptive PNG must stay lossless PNG"
        );
        assert_eq!(rescued.bytes, bal_len);
    }

    #[test]
    fn encode_capture_crops_zoom_before_downscaling_at_hidpi() {
        // Logical 3840x1200 at 1.5x scale = physical 5760x1800.
        // Fill with red, put a green 300x225 physical patch at physical (3600, 450) = logical (2400, 300, 200x150).
        let w = 5760u32;
        let h = 1800u32;
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        for px in pixels.as_chunks_mut::<4>().0 {
            px.copy_from_slice(&[0x11, 0x22, 0xcc, 0xff]); // red in BGRA
        }
        for y in 450..675 {
            for x in 3600..3900 {
                let i = (y as usize * w as usize + x as usize) * 4;
                pixels[i..i + 4].copy_from_slice(&[0x33, 0xaa, 0x11, 0xff]); // green in BGRA
            }
        }
        let frame = RawFrame {
            width: w,
            height: h,
            format: wl_shm::format::ARGB8888,
            pixels,
            title: None,
            app_id: None,
        };
        let crop = LogicalCrop {
            x: 2400,
            y: 300,
            width: 200,
            height: 150,
            logical_width: 3840,
            logical_height: 1200,
        };
        let zoomed = encode_capture_frame(&frame, Some(crop)).expect("zoom crop");
        assert_eq!(
            (zoomed.width, zoomed.height),
            (300, 225),
            "zoom must preserve native 1.5x physical pixels without pre-downscaling"
        );
        let (_, _, color, rgb) = decode_png(&decode_base64(&zoomed.data_base64).unwrap());
        assert_eq!(color, png::ColorType::Rgb);
        let center = ((112 * 300 + 150) * 3) as usize;
        assert_eq!(&rgb[center..center + 3], &[0x11, 0xaa, 0x33]);

        // Out-of-bounds crop is rejected cleanly.
        let oob = LogicalCrop {
            x: 3700,
            y: 0,
            width: 200,
            height: 100,
            logical_width: 3840,
            logical_height: 1200,
        };
        assert!(encode_capture_frame(&frame, Some(oob)).is_err());
    }

    fn send_msg(conn: &mut Connection, object: u32, msg: impl Encode) {
        let mut writer = ArgWriter::default();
        let opcode = msg.opcode();
        msg.encode(&mut writer);
        let (bytes, fds) = writer.finish(object, opcode).unwrap();
        conn.queue(bytes, fds).unwrap();
        while !conn.flush().unwrap() {
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn next_msg(conn: &mut Connection) -> Option<Incoming> {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Ok(Some(msg)) = conn.next_message() {
                return Some(msg);
            }
            match conn.fill() {
                Ok(0) => {
                    if Instant::now() >= deadline {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(2));
                }
                Ok(_) => {}
                Err(_) => return None,
            }
        }
    }

    /// Minimal in-process fake Fulcrum speaking `crowbar_agent_manager_v1` and
    /// `ext-image-copy-capture-v1` + `ext-foreign-toplevel-list-v1` over real
    /// Unix sockets to test Lever's Wayland manager, capture client, and worker.
    #[test]
    fn wayland_manager_capture_client_and_off_loop_worker_roundtrip_against_fake_fulcrum() {
        let dir = std::env::temp_dir().join(format!(
            "lever-wl-test-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mgr_path = dir.join("agent-wl");
        let mgr_listener = UnixListener::bind(&mgr_path).unwrap();
        let thread_dir = dir.join("threads");
        std::fs::create_dir_all(&thread_dir).unwrap();

        let thread_dir_srv = thread_dir.clone();
        let server = std::thread::spawn(move || {
            let (stream, _) = mgr_listener.accept().unwrap();
            let mut conn = Connection::new(stream).unwrap();
            let mut registry_id = 0u32;
            let mut manager_id = 0u32;
            let mut child_threads = Vec::new();
            let mut sock_counter = 0u32;

            while let Some(msg) = next_msg(&mut conn) {
                let mut reader = ArgReader::new(&msg.body, conn.fds());
                if msg.header.object == DISPLAY_ID {
                    match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                        wl_display::Request::GetRegistry { registry } => {
                            registry_id = registry.0;
                            send_msg(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name: 1,
                                    interface: crowbar_agent_manager_v1::NAME.into(),
                                    version: 1,
                                },
                            );
                        }
                        wl_display::Request::Sync { callback } => {
                            send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                        }
                    }
                } else if msg.header.object == registry_id {
                    let wl_registry::Request::Bind { id, .. } =
                        wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
                    manager_id = id.id;
                } else if msg.header.object == manager_id {
                    if let crowbar_agent_manager_v1::Request::CreateThreadSocket { id, thread_id } =
                        crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader).unwrap()
                    {
                        sock_counter += 1;
                        let sock_path = thread_dir_srv.join(format!("t-{sock_counter}"));
                        let t_listener = UnixListener::bind(&sock_path).unwrap();
                        t_listener.set_nonblocking(true).unwrap();
                        let path_str = sock_path.to_string_lossy().into_owned();
                        send_msg(
                            &mut conn,
                            id.0,
                            crowbar_thread_socket_v1::Event::Ready { path: path_str },
                        );

                        let tid = thread_id.clone();
                        let sp = sock_path.clone();
                        child_threads.push(std::thread::spawn(move || {
                            let deadline = Instant::now() + Duration::from_secs(3);
                            let stream = loop {
                                match t_listener.accept() {
                                    Ok((s, _)) => break s,
                                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                                        if Instant::now() >= deadline {
                                            let _ = std::fs::remove_file(&sp);
                                            return;
                                        }
                                        std::thread::sleep(Duration::from_millis(5));
                                    }
                                    Err(_) => return,
                                }
                            };
                            serve_fake_thread_socket(stream, &tid);
                            let _ = std::fs::remove_file(&sp);
                        }));
                    }
                } else if let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                    crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
                {
                    // Destroy accepted.
                }
            }
            for h in child_threads {
                let _ = h.join();
            }
        });

        let mut mgr = FulcrumWaylandManager::new(mgr_path.clone());
        let sock_a = mgr
            .ensure_thread_socket("t-alpha", Duration::from_secs(2))
            .expect("sock alpha");
        let sock_b = mgr
            .ensure_thread_socket("t-beta", Duration::from_secs(2))
            .expect("sock beta");
        assert_ne!(sock_a, sock_b);

        // Run a capture off-loop through CaptureWorker!
        let worker = CaptureWorker::start().expect("start worker");
        let job_id = worker
            .submit(vec![CaptureSpec {
                socket_path: sock_a.clone(),
                alias_socket_path: None,
                target: CaptureTarget::Window { id: "0x2".into() },
                crop: None,
                timeout: Duration::from_secs(2),
                snapshot: None,
                damage_mode: DamageMode::OneShot,
                thread: None,
            }])
            .expect("submit job");

        // Wait on the worker's wake pipe via poll(2) just like Lever's main loop.
        let mut pfd = [libc::pollfd {
            fd: worker.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let polled = crate::sys::poll(&mut pfd, 3000).expect("poll capture wake pipe");
        assert!(polled > 0 && pfd[0].revents & libc::POLLIN != 0);
        let done = worker.drain();
        assert_eq!(done.len(), 1);
        assert_eq!(done[0].id, job_id);
        let CaptureOutcome::Captured(cap) = done[0].results[0].result.as_ref().expect("window capture payload") else {
            panic!("expected captured frame");
        };
        assert_eq!(cap.kind, "window");
        assert_eq!(cap.target, "0x2");
        assert_eq!(cap.title.as_deref(), Some("notes.md"));
        assert_eq!(cap.app_id.as_deref(), Some("com.crowbaros.Editor"));
        assert_eq!((cap.width, cap.height), (16, 12));
        let (_, _, color, rgb) = decode_png(&decode_base64(&cap.data_base64).unwrap());
        assert_eq!(color, png::ColorType::Rgb);
        assert_eq!(&rgb[0..3], &[0xee, 0x44, 0x22]);

        // Thread beta is not shared window 0x2 -> returns NotShared.
        let job_b = worker
            .submit(vec![CaptureSpec {
                socket_path: sock_b.clone(),
                alias_socket_path: None,
                target: CaptureTarget::Window { id: "0x2".into() },
                crop: None,
                timeout: Duration::from_secs(2),
                snapshot: None,
                damage_mode: DamageMode::OneShot,
                thread: None,
            }])
            .unwrap();
        let _ = crate::sys::poll(&mut pfd, 3000).unwrap();
        let done_b = worker.drain();
        assert_eq!(done_b[0].id, job_b);
        assert_eq!(done_b[0].results[0].result, Err(FulcrumError::NotShared));

        mgr.destroy_thread_socket("t-alpha");
        mgr.destroy_thread_socket("t-beta");
        mgr.shutdown();
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn capture_worker_reuses_session_and_reports_unchanged_until_source_damages() {
        use std::sync::atomic::{AtomicBool, AtomicU8, AtomicUsize, Ordering};

        let dir = std::env::temp_dir().join(format!(
            "lever-wl-damage-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let sock_path = dir.join("thread-wl");
        let listener = UnixListener::bind(&sock_path).unwrap();
        listener.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let color_gen = Arc::new(AtomicU8::new(1));
        let force_stop_next = Arc::new(AtomicBool::new(false));
        let race_discarded_ready_next = Arc::new(AtomicBool::new(false));
        let title_update_next = Arc::new(AtomicBool::new(false));
        let slow_mode_next = Arc::new(AtomicBool::new(false));
        let hotplug_output_next = Arc::new(AtomicBool::new(false));
        let sessions_opened = Arc::new(AtomicUsize::new(0));

        let stop_bg = Arc::clone(&stop);
        let color_bg = Arc::clone(&color_gen);
        let force_stop_bg = Arc::clone(&force_stop_next);
        let race_bg = Arc::clone(&race_discarded_ready_next);
        let title_bg = Arc::clone(&title_update_next);
        let slow_mode_bg = Arc::clone(&slow_mode_next);
        let hotplug_bg = Arc::clone(&hotplug_output_next);
        let sessions_bg = Arc::clone(&sessions_opened);
        let server = std::thread::spawn(move || {
            let mut conns = Vec::new();
            while !stop_bg.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok((stream, _)) => {
                        let stop_c = Arc::clone(&stop_bg);
                        let color_c = Arc::clone(&color_bg);
                        let force_stop_c = Arc::clone(&force_stop_bg);
                        let race_c = Arc::clone(&race_bg);
                        let title_c = Arc::clone(&title_bg);
                        let slow_mode_c = Arc::clone(&slow_mode_bg);
                        let hotplug_c = Arc::clone(&hotplug_bg);
                        let sessions_c = Arc::clone(&sessions_bg);
                        conns.push(std::thread::spawn(move || {
                            let mut conn = Connection::new(stream).unwrap();
                            let mut registry_id = 0u32;
                            let mut shm_id = 0u32;
                            let mut output_id = 0u32;
                            let mut toplevel_list_id = 0u32;
                            let mut toplevel_list_destroyed = false;
                            let mut toplevel_src_mgr = 0u32;
                            let mut cap_mgr = 0u32;
                            let mut pools: HashMap<u32, OwnedFd> = HashMap::new();
                            let mut buffers: HashMap<u32, u32> = HashMap::new();
                            let mut session_id = 0u32;
                            let mut last_sent_gen: Option<u8> = None;
                            let mut last_parked_frame: Option<u32> = None;
                            let mut frames: HashMap<u32, Option<u32>> = HashMap::new();

                            while !stop_c.load(Ordering::Relaxed) {
                                let Some(msg) = next_msg(&mut conn) else {
                                    break;
                                };
                                let mut reader = ArgReader::new(&msg.body, conn.fds());
                                let obj = msg.header.object;
                                if obj == DISPLAY_ID {
                                    match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                                        wl_display::Request::GetRegistry { registry } => {
                                            registry_id = registry.0;
                                            for (name, iface, ver) in [
                                                (1, wl_shm::NAME, 1),
                                                (2, ext_foreign_toplevel_list_v1::NAME, 1),
                                                (3, ext_foreign_toplevel_image_capture_source_manager_v1::NAME, 1),
                                                (4, ext_image_copy_capture_manager_v1::NAME, 1),
                                                (5, wl_output::NAME, 4),
                                            ] {
                                                send_msg(
                                                    &mut conn,
                                                    registry_id,
                                                    wl_registry::Event::Global {
                                                        name,
                                                        interface: iface.into(),
                                                        version: ver,
                                                    },
                                                );
                                            }
                                        }
                                        wl_display::Request::Sync { callback } => {
                                            send_msg(
                                                &mut conn,
                                                callback.0,
                                                wl_callback::Event::Done { callback_data: 0 },
                                            );
                                        }
                                    }
                                } else if obj == registry_id {
                                    let wl_registry::Request::Bind { id, .. } =
                                        wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
                                    match id.interface.as_str() {
                                        wl_shm::NAME => shm_id = id.id,
                                        wl_output::NAME => {
                                            output_id = id.id;
                                            send_msg(
                                                &mut conn,
                                                output_id,
                                                wl_output::Event::Mode {
                                                    flags: wl_output::mode::CURRENT,
                                                    width: 1920,
                                                    height: 1080,
                                                    refresh: 60_000,
                                                },
                                            );
                                            send_msg(&mut conn, output_id, wl_output::Event::Done);
                                        }
                                        ext_foreign_toplevel_list_v1::NAME => {
                                            let list_id = id.id;
                                            toplevel_list_id = list_id;
                                            let handle_id = 0xff00_0001;
                                            send_msg(
                                                &mut conn,
                                                list_id,
                                                ext_foreign_toplevel_list_v1::Event::Toplevel {
                                                    toplevel: NewId(handle_id),
                                                },
                                            );
                                            send_msg(
                                                &mut conn,
                                                handle_id,
                                                ext_foreign_toplevel_handle_v1::Event::Identifier {
                                                    identifier: "0x7".into(),
                                                },
                                            );
                                            send_msg(
                                                &mut conn,
                                                handle_id,
                                                ext_foreign_toplevel_handle_v1::Event::Title {
                                                    title: "Terminal".into(),
                                                },
                                            );
                                            send_msg(
                                                &mut conn,
                                                handle_id,
                                                ext_foreign_toplevel_handle_v1::Event::AppId { app_id: "foot".into() },
                                            );
                                            send_msg(&mut conn, handle_id, ext_foreign_toplevel_handle_v1::Event::Done);
                                        }
                                        ext_foreign_toplevel_image_capture_source_manager_v1::NAME => {
                                            toplevel_src_mgr = id.id
                                        }
                                        ext_image_copy_capture_manager_v1::NAME => cap_mgr = id.id,
                                        _ => {}
                                    }
                                } else if obj == shm_id {
                                    if let wl_shm::Request::CreatePool { id, fd, .. } =
                                        wl_shm::Request::decode(msg.header.opcode, &mut reader).unwrap()
                                    {
                                        pools.insert(id.0, fd);
                                    }
                                } else if pools.contains_key(&obj) {
                                    if let Ok(wl_shm_pool::Request::CreateBuffer { id, .. }) =
                                        wl_shm_pool::Request::decode(msg.header.opcode, &mut reader)
                                    {
                                        buffers.insert(id.0, obj);
                                    }
                                } else if obj == toplevel_list_id {
                                    if let Ok(ext_foreign_toplevel_list_v1::Request::Destroy) =
                                        ext_foreign_toplevel_list_v1::Request::decode(msg.header.opcode, &mut reader)
                                    {
                                        toplevel_list_destroyed = true;
                                    }
                                } else if obj == toplevel_src_mgr {
                                    let _ = ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(
                                        msg.header.opcode,
                                        &mut reader,
                                    );
                                } else if obj == cap_mgr {
                                    if let ext_image_copy_capture_manager_v1::Request::CreateSession {
                                        session, ..
                                    } = ext_image_copy_capture_manager_v1::Request::decode(
                                        msg.header.opcode,
                                        &mut reader,
                                    )
                                    .unwrap()
                                    {
                                        session_id = session.0;
                                        sessions_c.fetch_add(1, Ordering::SeqCst);
                                        send_msg(
                                            &mut conn,
                                            session_id,
                                            ext_image_copy_capture_session_v1::Event::BufferSize {
                                                width: 8,
                                                height: 8,
                                            },
                                        );
                                        send_msg(
                                            &mut conn,
                                            session_id,
                                            ext_image_copy_capture_session_v1::Event::ShmFormat {
                                                format: wl_shm::format::ARGB8888,
                                            },
                                        );
                                        send_msg(&mut conn, session_id, ext_image_copy_capture_session_v1::Event::Done);
                                    }
                                } else if obj == session_id {
                                    if let Ok(ext_image_copy_capture_session_v1::Request::CreateFrame { frame }) =
                                        ext_image_copy_capture_session_v1::Request::decode(
                                            msg.header.opcode,
                                            &mut reader,
                                        )
                                    {
                                        frames.insert(frame.0, None);
                                    }
                                } else if let Some(attached) = frames.get_mut(&obj)
                                    && let Ok(req) =
                                        ext_image_copy_capture_frame_v1::Request::decode(msg.header.opcode, &mut reader)
                                {
                                    match req {
                                        ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                                            *attached = Some(buffer.0);
                                        }
                                        ext_image_copy_capture_frame_v1::Request::Capture => {
                                            if race_c.swap(false, Ordering::SeqCst)
                                                && let Some(prev_fid) = last_parked_frame.take()
                                            {
                                                // Simulate Fulcrum emitting a delayed `Ready` on the
                                                // previously discarded probe frame right as the next
                                                // probe arrives, while leaving the new frame parked.
                                                send_msg(
                                                    &mut conn,
                                                    prev_fid,
                                                    ext_image_copy_capture_frame_v1::Event::Ready,
                                                );
                                                continue;
                                            }
                                            if force_stop_c.swap(false, Ordering::SeqCst) {
                                                send_msg(
                                                    &mut conn,
                                                    session_id,
                                                    ext_image_copy_capture_session_v1::Event::Stopped,
                                                );
                                                send_msg(
                                                    &mut conn,
                                                    obj,
                                                    ext_image_copy_capture_frame_v1::Event::Failed {
                                                        reason:
                                                            ext_image_copy_capture_frame_v1::failure_reason::STOPPED,
                                                    },
                                                );
                                                continue;
                                            }
                                            let cur = color_c.load(Ordering::SeqCst);
                                            if last_sent_gen == Some(cur) {
                                                // Mirror Fulcrum: only emit Title updates when the toplevel
                                                // list was stopped (not destroyed/orphaned).
                                                if !toplevel_list_destroyed && title_c.swap(false, Ordering::SeqCst) {
                                                    send_msg(
                                                        &mut conn,
                                                        0xff00_0001,
                                                        ext_foreign_toplevel_handle_v1::Event::Title {
                                                            title: "Terminal — ~/proj".into(),
                                                        },
                                                    );
                                                    send_msg(
                                                        &mut conn,
                                                        0xff00_0001,
                                                        ext_foreign_toplevel_handle_v1::Event::Done,
                                                    );
                                                }
                                                if output_id != 0 && slow_mode_c.swap(false, Ordering::SeqCst) {
                                                    send_msg(
                                                        &mut conn,
                                                        output_id,
                                                        wl_output::Event::Mode {
                                                            flags: wl_output::mode::CURRENT,
                                                            width: 1920,
                                                            height: 1080,
                                                            refresh: 20_000,
                                                        },
                                                    );
                                                    send_msg(&mut conn, output_id, wl_output::Event::Done);
                                                }
                                                if hotplug_c.swap(false, Ordering::SeqCst) {
                                                    send_msg(
                                                        &mut conn,
                                                        registry_id,
                                                        wl_registry::Event::Global {
                                                            name: 6,
                                                            interface: wl_output::NAME.into(),
                                                            version: 4,
                                                        },
                                                    );
                                                }
                                                // Unchanged: park the frame so trailing wl_display.sync arrives first.
                                                last_parked_frame = Some(obj);
                                                continue;
                                            }
                                            last_sent_gen = Some(cur);
                                            last_parked_frame = None;
                                            let buf_id = attached.unwrap();
                                            let pool = buffers[&buf_id];
                                            let fd = &pools[&pool];
                                            let bgra = if cur == 1 {
                                                [0x10u8, 0x20, 0x30, 0xff]
                                            } else {
                                                [0x40u8, 0x80, 0xc0, 0xff]
                                            };
                                            pwrite(fd, &bgra.repeat(8 * 8), 0).unwrap();
                                            send_msg(&mut conn, obj, ext_image_copy_capture_frame_v1::Event::Ready);
                                        }
                                        ext_image_copy_capture_frame_v1::Request::Destroy => {
                                            frames.remove(&obj);
                                        }
                                        _ => {}
                                    }
                                }
                            }
                        }));
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                    Err(_) => break,
                }
            }
            for h in conns {
                let _ = h.join();
            }
        });

        let worker = CaptureWorker::start().expect("start worker");
        let mut pfd = [libc::pollfd {
            fd: worker.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let mut run_one = |damage_mode: DamageMode| {
            worker
                .submit(vec![CaptureSpec {
                    socket_path: sock_path.clone(),
                    alias_socket_path: None,
                    target: CaptureTarget::Window { id: "0x7".into() },
                    crop: None,
                    timeout: Duration::from_secs(2),
                    snapshot: None,
                    damage_mode,
                    thread: None,
                }])
                .unwrap();
            let polled = crate::sys::poll(&mut pfd, 3000).unwrap();
            assert!(polled > 0);
            worker.drain().pop().unwrap().results.pop().unwrap().result
        };

        // 1. First capture opens one session and returns Captured.
        let CaptureOutcome::Captured(first) = run_one(DamageMode::ReuseIfUnchanged).expect("first capture") else {
            panic!("first capture must return image");
        };
        assert_eq!(first.target, "0x7");
        assert_eq!(sessions_opened.load(Ordering::SeqCst), 1);

        // 2. Second capture with no damage reuses the cached session and returns Unchanged.
        let CaptureOutcome::Unchanged(unchanged) = run_one(DamageMode::ReuseIfUnchanged).expect("unchanged capture")
        else {
            panic!("second capture without damage must return Unchanged");
        };
        assert_eq!(unchanged.kind, "window");
        assert_eq!(unchanged.target, "0x7");
        assert_eq!(unchanged.title.as_deref(), Some("Terminal"));
        assert_eq!(unchanged.app_id.as_deref(), Some("foot"));
        assert_eq!(sessions_opened.load(Ordering::SeqCst), 1);

        // 2b. Live Title updates continue flowing on the retained target handle
        //     because open_capture_session stops (without destroying) the list.
        title_update_next.store(true, Ordering::SeqCst);
        let CaptureOutcome::Unchanged(renamed) = run_one(DamageMode::ReuseIfUnchanged).expect("renamed unchanged")
        else {
            panic!("renamed window without pixel damage must still return Unchanged");
        };
        assert_eq!(renamed.title.as_deref(), Some("Terminal — ~/proj"));
        assert_eq!(sessions_opened.load(Ordering::SeqCst), 1);

        // 2c. Output mode refresh drop updates the cached session's pacing guard
        //     dynamically (20 Hz -> 55 ms guard) so rapid probes do not outrun Fulcrum.
        slow_mode_next.store(true, Ordering::SeqCst);
        assert!(matches!(
            run_one(DamageMode::ReuseIfUnchanged),
            Ok(CaptureOutcome::Unchanged(_))
        ));
        color_gen.store(3, Ordering::SeqCst);
        let CaptureOutcome::Captured(_) = run_one(DamageMode::ReuseIfUnchanged).expect("capture at 20 Hz") else {
            panic!("damaged capture at 20 Hz must return image");
        };
        let t_before = Instant::now();
        assert!(matches!(
            run_one(DamageMode::ReuseIfUnchanged),
            Ok(CaptureOutcome::Unchanged(_))
        ));
        assert!(
            t_before.elapsed() >= Duration::from_millis(45),
            "cached session must apply updated 20 Hz pacing guard (~55 ms), took {:?}",
            t_before.elapsed()
        );
        // Hotplugging a new wl_output invalidates the cached session so the next
        // capture reopens against the updated output set.
        hotplug_output_next.store(true, Ordering::SeqCst);
        assert!(matches!(
            run_one(DamageMode::ReuseIfUnchanged),
            Ok(CaptureOutcome::Captured(_))
        ));
        assert_eq!(sessions_opened.load(Ordering::SeqCst), 2);
        color_gen.store(1, Ordering::SeqCst);
        assert!(matches!(
            run_one(DamageMode::ReuseIfUnchanged),
            Ok(CaptureOutcome::Captured(_))
        ));

        // 3. One-shot zoom-style capture still returns an image without disturbing the cached session.
        let CaptureOutcome::Captured(_) = run_one(DamageMode::OneShot).expect("one-shot zoom") else {
            panic!("one-shot capture must return image");
        };
        assert!(matches!(
            run_one(DamageMode::ReuseIfUnchanged),
            Ok(CaptureOutcome::Unchanged(_))
        ));

        // 4. Delayed `Ready` on the previously discarded probe frame arriving during
        //    the next probe drops the stale session and captures a fresh frame instead
        //    of swallowing the change as a false `Unchanged`.
        race_discarded_ready_next.store(true, Ordering::SeqCst);
        let CaptureOutcome::Captured(_) = run_one(DamageMode::ReuseIfUnchanged).expect("race recovery") else {
            panic!("delayed Ready on discarded probe frame must trigger fresh capture");
        };
        assert_eq!(sessions_opened.load(Ordering::SeqCst), 4);

        // 5. After source damage, the cached session delivers the updated pixels.
        color_gen.store(2, Ordering::SeqCst);
        let CaptureOutcome::Captured(updated) = run_one(DamageMode::ReuseIfUnchanged).expect("damaged capture") else {
            panic!("damaged source must return new image");
        };
        let (_, _, color, rgb) = decode_png(&decode_base64(&updated.data_base64).unwrap());
        assert_eq!(color, png::ColorType::Rgb);
        assert_eq!(&rgb[0..3], &[0xc0, 0x80, 0x40]);

        // 6. If the cached session is stopped, Lever drops it and opens a fresh session cleanly.
        force_stop_next.store(true, Ordering::SeqCst);
        let CaptureOutcome::Captured(_) = run_one(DamageMode::ReuseIfUnchanged).expect("recovery after stop") else {
            panic!("fresh session after Stopped must deliver frame");
        };

        worker.drop_socket(sock_path.clone());
        drop(worker);
        stop.store(true, Ordering::SeqCst);
        let _ = server.join();
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn serve_fake_thread_socket(stream: UnixStream, thread_id: &str) {
        let mut conn = Connection::new(stream).unwrap();
        let mut registry_id = 0u32;
        let mut shm_id = 0u32;
        let mut toplevel_src_mgr = 0u32;
        let mut cap_mgr = 0u32;
        let mut pools: HashMap<u32, OwnedFd> = HashMap::new();
        let mut buffers: HashMap<u32, u32> = HashMap::new(); // buffer -> pool
        let mut session_id = 0u32;
        let mut frame_id = 0u32;
        let mut attached_buf = 0u32;
        let mut fail_constraints_once = true;

        while let Some(msg) = next_msg(&mut conn) {
            let mut reader = ArgReader::new(&msg.body, conn.fds());
            let obj = msg.header.object;
            if obj == DISPLAY_ID {
                match wl_display::Request::decode(msg.header.opcode, &mut reader).unwrap() {
                    wl_display::Request::GetRegistry { registry } => {
                        registry_id = registry.0;
                        for (name, iface) in [
                            (1, wl_shm::NAME),
                            (2, ext_foreign_toplevel_list_v1::NAME),
                            (3, ext_foreign_toplevel_image_capture_source_manager_v1::NAME),
                            (4, ext_image_copy_capture_manager_v1::NAME),
                        ] {
                            send_msg(
                                &mut conn,
                                registry_id,
                                wl_registry::Event::Global {
                                    name,
                                    interface: iface.into(),
                                    version: 1,
                                },
                            );
                        }
                    }
                    wl_display::Request::Sync { callback } => {
                        send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                    }
                }
            } else if obj == registry_id {
                let wl_registry::Request::Bind { id, .. } =
                    wl_registry::Request::decode(msg.header.opcode, &mut reader).unwrap();
                match id.interface.as_str() {
                    wl_shm::NAME => shm_id = id.id,
                    ext_foreign_toplevel_list_v1::NAME => {
                        let list_id = id.id;
                        if thread_id == "t-alpha" {
                            let handle_id = 0xff00_0001;
                            send_msg(
                                &mut conn,
                                list_id,
                                ext_foreign_toplevel_list_v1::Event::Toplevel {
                                    toplevel: NewId(handle_id),
                                },
                            );
                            send_msg(
                                &mut conn,
                                handle_id,
                                ext_foreign_toplevel_handle_v1::Event::Identifier {
                                    identifier: "0x2".into(),
                                },
                            );
                            send_msg(
                                &mut conn,
                                handle_id,
                                ext_foreign_toplevel_handle_v1::Event::Title {
                                    title: "notes.md".into(),
                                },
                            );
                            send_msg(
                                &mut conn,
                                handle_id,
                                ext_foreign_toplevel_handle_v1::Event::AppId {
                                    app_id: "com.crowbaros.Editor".into(),
                                },
                            );
                            send_msg(&mut conn, handle_id, ext_foreign_toplevel_handle_v1::Event::Done);
                        }
                    }
                    ext_foreign_toplevel_image_capture_source_manager_v1::NAME => toplevel_src_mgr = id.id,
                    ext_image_copy_capture_manager_v1::NAME => cap_mgr = id.id,
                    _ => {}
                }
            } else if obj == shm_id {
                if let wl_shm::Request::CreatePool { id, fd, .. } =
                    wl_shm::Request::decode(msg.header.opcode, &mut reader).unwrap()
                {
                    pools.insert(id.0, fd);
                }
            } else if pools.contains_key(&obj) {
                if let Ok(wl_shm_pool::Request::CreateBuffer { id, .. }) =
                    wl_shm_pool::Request::decode(msg.header.opcode, &mut reader)
                {
                    buffers.insert(id.0, obj);
                }
            } else if obj == toplevel_src_mgr {
                let _ = ext_foreign_toplevel_image_capture_source_manager_v1::Request::decode(
                    msg.header.opcode,
                    &mut reader,
                );
            } else if obj == cap_mgr {
                if let ext_image_copy_capture_manager_v1::Request::CreateSession { session, .. } =
                    ext_image_copy_capture_manager_v1::Request::decode(msg.header.opcode, &mut reader).unwrap()
                {
                    session_id = session.0;
                    send_msg(
                        &mut conn,
                        session_id,
                        ext_image_copy_capture_session_v1::Event::BufferSize { width: 8, height: 8 },
                    );
                    send_msg(
                        &mut conn,
                        session_id,
                        ext_image_copy_capture_session_v1::Event::ShmFormat {
                            format: wl_shm::format::ARGB8888,
                        },
                    );
                    send_msg(&mut conn, session_id, ext_image_copy_capture_session_v1::Event::Done);
                }
            } else if obj == session_id {
                if let Ok(ext_image_copy_capture_session_v1::Request::CreateFrame { frame }) =
                    ext_image_copy_capture_session_v1::Request::decode(msg.header.opcode, &mut reader)
                {
                    frame_id = frame.0;
                }
            } else if obj == frame_id
                && let Ok(req) = ext_image_copy_capture_frame_v1::Request::decode(msg.header.opcode, &mut reader)
            {
                match req {
                    ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => attached_buf = buffer.0,
                    ext_image_copy_capture_frame_v1::Request::Capture => {
                        if fail_constraints_once {
                            // Exercise Lever's BUFFER_CONSTRAINTS resize retry!
                            fail_constraints_once = false;
                            send_msg(
                                &mut conn,
                                session_id,
                                ext_image_copy_capture_session_v1::Event::BufferSize { width: 16, height: 12 },
                            );
                            send_msg(&mut conn, session_id, ext_image_copy_capture_session_v1::Event::Done);
                            send_msg(
                                &mut conn,
                                frame_id,
                                ext_image_copy_capture_frame_v1::Event::Failed {
                                    reason: ext_image_copy_capture_frame_v1::failure_reason::BUFFER_CONSTRAINTS,
                                },
                            );
                        } else {
                            let pool = buffers[&attached_buf];
                            let fd = &pools[&pool];
                            // BGRA for RGBA [0xee, 0x44, 0x22, 0xff]
                            let pixels = [0x22u8, 0x44, 0xee, 0xff].repeat(16 * 12);
                            pwrite(fd, &pixels, 0).unwrap();
                            send_msg(&mut conn, frame_id, ext_image_copy_capture_frame_v1::Event::Ready);
                        }
                    }
                    _ => {}
                }
            }
        }
    }

    #[test]
    fn refused_thread_socket_keeps_manager_connection_and_destroys_refused_object() {
        use std::sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        };

        let dir = std::env::temp_dir().join(format!(
            "lever-wl-refuse-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mgr_path = dir.join("mgr");
        let t1_path = dir.join("t1");
        let t3_path = dir.join("t3");
        let t_slow_path = dir.join("t-slow");
        std::fs::write(&t1_path, b"").unwrap();
        std::fs::write(&t3_path, b"").unwrap();
        std::fs::write(&t_slow_path, b"").unwrap();
        let mgr_listener = std::os::unix::net::UnixListener::bind(&mgr_path).unwrap();

        let connects = Arc::new(AtomicUsize::new(0));
        let destroyed_refused = Arc::new(AtomicUsize::new(0));
        let destroyed_timed_out = Arc::new(AtomicUsize::new(0));
        let connects_bg = Arc::clone(&connects);
        let destroyed_bg = Arc::clone(&destroyed_refused);
        let destroyed_timeout_bg = Arc::clone(&destroyed_timed_out);
        let t1_str = t1_path.to_string_lossy().into_owned();
        let t3_str = t3_path.to_string_lossy().into_owned();
        let t_slow_str = t_slow_path.to_string_lossy().into_owned();

        let server = std::thread::spawn(move || {
            let (stream, _) = mgr_listener.accept().unwrap();
            connects_bg.fetch_add(1, Ordering::SeqCst);
            let mut conn = Connection::new(stream).unwrap();
            let mut mgr_id = 0u32;
            let mut reg_id = 0u32;
            let mut refused_obj_id = 0u32;
            let mut timed_out_obj_id = 0u32;
            while let Some(msg) = next_msg(&mut conn) {
                let mut reader = ArgReader::new(&msg.body, conn.fds());
                let obj = msg.header.object;
                if obj == 1 {
                    if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                        match req {
                            wl_display::Request::Sync { callback } => {
                                send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                            }
                            wl_display::Request::GetRegistry { registry } => {
                                reg_id = registry.0;
                                send_msg(
                                    &mut conn,
                                    reg_id,
                                    wl_registry::Event::Global {
                                        name: 1,
                                        interface: crowbar_agent_manager_v1::NAME.to_string(),
                                        version: 1,
                                    },
                                );
                            }
                        }
                    }
                } else if obj == reg_id {
                    if let Ok(wl_registry::Request::Bind { id, .. }) =
                        wl_registry::Request::decode(msg.header.opcode, &mut reader)
                    {
                        mgr_id = id.id;
                    }
                } else if obj == mgr_id {
                    if let Ok(crowbar_agent_manager_v1::Request::CreateThreadSocket { id, thread_id }) =
                        crowbar_agent_manager_v1::Request::decode(msg.header.opcode, &mut reader)
                    {
                        match thread_id.as_str() {
                            "t-1" => send_msg(
                                &mut conn,
                                id.0,
                                crowbar_thread_socket_v1::Event::Ready { path: t1_str.clone() },
                            ),
                            "t-2-over-limit" => {
                                refused_obj_id = id.0;
                                send_msg(
                                    &mut conn,
                                    id.0,
                                    crowbar_thread_socket_v1::Event::Failed {
                                        reason: "thread socket limit reached".to_string(),
                                    },
                                );
                            }
                            "t-slow" => {
                                timed_out_obj_id = id.0;
                                // Reply past Lever's short deadline to exercise the timeout cleanup path.
                                std::thread::sleep(Duration::from_millis(120));
                                send_msg(
                                    &mut conn,
                                    id.0,
                                    crowbar_thread_socket_v1::Event::Ready {
                                        path: t_slow_str.clone(),
                                    },
                                );
                            }
                            "t-3" => send_msg(
                                &mut conn,
                                id.0,
                                crowbar_thread_socket_v1::Event::Ready { path: t3_str.clone() },
                            ),
                            _ => {}
                        }
                    }
                } else if obj == refused_obj_id
                    && let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                        crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
                {
                    destroyed_bg.fetch_add(1, Ordering::SeqCst);
                } else if obj == timed_out_obj_id
                    && let Ok(crowbar_thread_socket_v1::Request::Destroy) =
                        crowbar_thread_socket_v1::Request::decode(msg.header.opcode, &mut reader)
                {
                    destroyed_timeout_bg.fetch_add(1, Ordering::SeqCst);
                }
            }
        });

        let mut mgr = FulcrumWaylandManager::new(mgr_path);
        let p1 = mgr
            .ensure_thread_socket("t-1", Duration::from_secs(2))
            .expect("t-1 socket");
        assert_eq!(p1, t1_path);

        let refused = mgr.ensure_thread_socket("t-2-over-limit", Duration::from_secs(2));
        assert!(refused.is_err(), "t-2 must fail with refusal");

        let timed_out = mgr.ensure_thread_socket("t-slow", Duration::from_millis(40));
        assert!(timed_out.is_err(), "t-slow must fail with timeout");

        assert_eq!(
            mgr.ensure_thread_socket("t-1", Duration::from_secs(2)).unwrap(),
            t1_path
        );
        assert_eq!(
            mgr.ensure_thread_socket("t-3", Duration::from_secs(2)).unwrap(),
            t3_path
        );
        mgr.shutdown();
        server.join().unwrap();

        assert_eq!(
            connects.load(Ordering::SeqCst),
            1,
            "refusal or timeout must NOT drop and reconnect the manager connection"
        );
        assert_eq!(
            destroyed_refused.load(Ordering::SeqCst),
            1,
            "Lever must destroy refused crowbar_thread_socket_v1 object"
        );
        assert_eq!(
            destroyed_timed_out.load(Ordering::SeqCst),
            1,
            "Lever must destroy timed-out crowbar_thread_socket_v1 object to avoid leaking slots"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn expected_window_capture_pixel_size_matches_fulcrum_and_detects_resize() {
        assert_eq!(expected_window_capture_pixel_size(800, 600, 120), (800, 600));
        assert_eq!(expected_window_capture_pixel_size(800, 600, 180), (1200, 900));
        assert_ne!(expected_window_capture_pixel_size(800, 600, 180), (600, 450));
        // Capped at MAX_FULCRUM_CAPTURE_EDGE (4096) preserving aspect ratio.
        assert_eq!(expected_window_capture_pixel_size(4000, 2000, 240), (4096, 2048));
    }

    #[test]
    fn reconnect_generation_advances_on_connect_and_drop() {
        let dir = std::env::temp_dir().join(format!(
            "lever-wl-gen-{}-{}",
            std::process::id(),
            crate::sys::random_hex(4)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let mgr_path = dir.join("mgr");
        let listener = std::os::unix::net::UnixListener::bind(&mgr_path).unwrap();

        let server = std::thread::spawn(move || {
            for _ in 0..2 {
                let (stream, _) = listener.accept().unwrap();
                let mut conn = Connection::new(stream).unwrap();
                let mut reg_id = 0u32;
                while let Some(msg) = next_msg(&mut conn) {
                    let mut reader = ArgReader::new(&msg.body, conn.fds());
                    let obj = msg.header.object;
                    if obj == 1 {
                        if let Ok(req) = wl_display::Request::decode(msg.header.opcode, &mut reader) {
                            match req {
                                wl_display::Request::Sync { callback } => {
                                    send_msg(&mut conn, callback.0, wl_callback::Event::Done { callback_data: 0 });
                                }
                                wl_display::Request::GetRegistry { registry } => {
                                    reg_id = registry.0;
                                    send_msg(
                                        &mut conn,
                                        reg_id,
                                        wl_registry::Event::Global {
                                            name: 1,
                                            interface: crowbar_agent_manager_v1::NAME.to_string(),
                                            version: 1,
                                        },
                                    );
                                }
                            }
                        }
                    } else if obj == reg_id
                        && let Ok(wl_registry::Request::Bind { .. }) =
                            wl_registry::Request::decode(msg.header.opcode, &mut reader)
                    {
                        // Drop the connection right after bind to simulate Fulcrum restart.
                        break;
                    }
                }
            }
        });

        let mut mgr = FulcrumWaylandManager::new(mgr_path);
        assert_eq!(mgr.reconnect_generation(), 0);
        mgr.try_connect(Duration::from_secs(2));
        let gen1 = mgr.reconnect_generation();
        assert!(gen1 > 0, "initial connect must advance reconnect_generation");

        // Wait briefly for server to close stream, then reconnect.
        std::thread::sleep(Duration::from_millis(40));
        assert!(mgr.reconnect_if_needed(Duration::from_secs(2), Duration::ZERO, true));
        assert!(
            mgr.reconnect_generation() > gen1,
            "reconnecting after Fulcrum restart must advance reconnect_generation"
        );
        mgr.shutdown();
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn refresh_tree_watch_scales_emits_updated_watch_when_display_scale_changes() {
        let mut context = ContextCache::default();
        context.apply(crowbar_agent_context_v1::Event::Display {
            name: "DP-1".into(),
            width: 1920,
            height: 1080,
            x: 0,
            y: 0,
            scale: 120,
        });
        context.apply(crowbar_agent_context_v1::Event::Window {
            id: "0x1".into(),
            app_id: "studio-settings".into(),
            title: "Studio Settings".into(),
            workspace: 1,
            display: Some("DP-1".into()),
            mode: crowbar_agent_context_v1::window_mode::FLOATING,
            x: 100,
            y: 100,
            width: 980,
            height: 720,
            attention: 0,
            thread: None,
        });
        context.apply(crowbar_agent_context_v1::Event::Done);

        let watch = crate::tree::bridge::Watch {
            window_id: "0x1".into(),
            pid: 42,
            title: "Studio Settings".into(),
            alike: 1,
            geometry: (0, 0, 980, 720),
            surface: (980, 720),
            scale_120: context.window_scale_120("0x1"),
        };
        assert_eq!(watch.scale_120, 120);

        let mut watches = HashMap::from([("0x1".to_string(), watch)]);
        let mut events = VecDeque::new();

        // Unchanged scale produces no event.
        refresh_tree_watch_scales(&context, &mut watches, &mut events);
        assert!(events.is_empty());

        // Display switches to 150% (180/120): Done triggers an updated Watch event.
        context.apply(crowbar_agent_context_v1::Event::Display {
            name: "DP-1".into(),
            width: 1920,
            height: 1080,
            x: 0,
            y: 0,
            scale: 180,
        });
        context.apply(crowbar_agent_context_v1::Event::Done);
        refresh_tree_watch_scales(&context, &mut watches, &mut events);

        assert_eq!(events.len(), 1);
        match events.pop_front().unwrap() {
            TreeBridgeEvent::Watch(updated) => {
                assert_eq!(updated.window_id, "0x1");
                assert_eq!(updated.scale_120, 180);
            }
            other => panic!("expected updated Watch event, got {other:?}"),
        }
        assert_eq!(watches["0x1"].scale_120, 180);

        // Subsequent Done at the same scale does not re-emit.
        refresh_tree_watch_scales(&context, &mut watches, &mut events);
        assert!(events.is_empty());
    }
}
