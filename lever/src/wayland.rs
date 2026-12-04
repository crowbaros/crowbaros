//! Wayland client for Lever (`--fulcrum-wayland-socket` and per-thread sockets),
//! native-resolution `ext-image-copy-capture-v1` frame capture, scaling/PNG
//! encoding, and an off-loop capture worker thread (CrowbarOS #531, #525).

use crate::fulcrum::{
    CapturePayload, DesktopContext, DesktopDisplay, DesktopWindow, FulcrumError, WindowRect, sanitize_label,
};
use fulcrum_wire::{
    ArgReader, ArgWriter, Connection, ConnectionError, DynamicNewId, Encode, Incoming, NewId, ObjectId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_thread_socket_v1},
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

/// Longest edge of an encoded capture PNG sent to a Model (pixels).
pub const MAX_CAPTURE_EDGE: u32 = 1920;
/// Maximum encoded PNG byte size accepted for a capture (6 MiB).
pub const MAX_CAPTURE_PNG_BYTES: usize = 6 * 1024 * 1024;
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

impl RawWayland {
    pub(crate) fn connect(path: &Path, deadline: Instant) -> Result<Self, WireError> {
        let stream = UnixStream::connect(path).map_err(|e| WireError::Connection(ConnectionError::Io(e)))?;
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

    fn drain_available(&mut self) -> Result<Vec<Incoming>, WireError> {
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

#[derive(Default)]
struct ContextCache {
    workspace: i32,
    active_window: Option<String>,
    locked: bool,
    pointer_display: Option<String>,
    displays: BTreeMap<String, DesktopDisplay>,
    windows: BTreeMap<String, DesktopWindow>,
    received_done: bool,
}

impl ContextCache {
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
            } => {
                let mode_str = match mode {
                    crowbar_agent_context_v1::window_mode::FLOATING => "floating",
                    crowbar_agent_context_v1::window_mode::TILED => "tiled",
                    crowbar_agent_context_v1::window_mode::MAXIMIZED => "maximized",
                    crowbar_agent_context_v1::window_mode::FULLSCREEN => "fullscreen",
                    _ => "floating",
                };
                let clean_id = sanitize_label(&id);
                self.windows.insert(
                    id,
                    DesktopWindow {
                        id: clean_id,
                        app_id: sanitize_label(&app_id),
                        title: sanitize_label(&title),
                        workspace: workspace as i32,
                        display: display.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty()),
                        mode: Some(mode_str.to_string()),
                        rect: Some(WindowRect { x, y, width, height }),
                        attention: attention != 0,
                    },
                );
            }
            crowbar_agent_context_v1::Event::WindowClosed { id } => {
                self.windows.remove(&id);
            }
            crowbar_agent_context_v1::Event::Done => {
                self.received_done = true;
            }
        }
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

struct ManagerConn {
    raw: RawWayland,
    manager_id: u32,
    context_id: Option<u32>,
    context: ContextCache,
    threads: HashMap<String, LiveThreadSocket>,
    ephemeral: HashMap<u32, PathBuf>,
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
            self.conn = Some(ManagerConn {
                raw,
                manager_id,
                context_id,
                context: ContextCache::default(),
                threads: HashMap::new(),
                ephemeral: HashMap::new(),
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
                conn.context.apply(ev);
            }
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
            let mut reader = ArgReader::new(&msg.body, conn.raw.fds());
            if msg.header.object == obj_id {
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
                drop(reader);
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

    /// Destroys the thread's Wayland socket on Fulcrum (called when a thread is
    /// archived, deleted, or its harness is torn down).
    pub fn destroy_thread_socket(&mut self, thread_id: &str) {
        let Some(conn) = self.conn.as_mut() else {
            return;
        };
        let Some(sock) = conn.threads.remove(thread_id) else {
            return;
        };
        let deadline = Instant::now() + Duration::from_millis(200);
        if conn
            .raw
            .send(sock.object_id, crowbar_thread_socket_v1::Request::Destroy, deadline)
            .is_err()
        {
            self.drop_connection();
        }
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
}

/// Which surface or output to capture on a thread's Wayland socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureTarget {
    Window { id: String },
    Display { name: String },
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

/// Scaled and PNG-encoded frame ready for MCP or prompt delivery.
#[derive(Debug, Clone)]
pub struct EncodedCapture {
    pub width: u32,
    pub height: u32,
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

/// Captures one native-resolution frame from `socket_path` using
/// `ext-image-copy-capture-v1`. Runs cleanly on any worker thread.
pub fn capture_frame_on_socket(
    socket_path: &Path,
    target: &CaptureTarget,
    timeout: Duration,
) -> Result<RawFrame, WaylandCaptureError> {
    let deadline = Instant::now() + timeout;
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

    let (source_id, captured_title, captured_app_id) = match target {
        CaptureTarget::Window { id } => {
            let list_id = raw
                .bind_global(ext_foreign_toplevel_list_v1::NAME, 1, deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
            let src_mgr_id = raw
                .bind_global(ext_foreign_toplevel_image_capture_source_manager_v1::NAME, 1, deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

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
                }
            }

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
            (source_id, entry.title.clone(), entry.app_id.clone())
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
            let mut outputs: BTreeMap<u32, String> = BTreeMap::new();
            for g in output_globals {
                let id = raw.alloc_id();
                raw.send(
                    raw.registry_id,
                    wl_registry::Request::Bind {
                        name: g.name,
                        id: DynamicNewId {
                            interface: g.interface,
                            version: g.version.min(4),
                            id,
                        },
                    },
                    deadline,
                )
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
                outputs.insert(id, String::new());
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
                if let std::collections::btree_map::Entry::Occupied(mut e) = outputs.entry(msg.header.object) {
                    let mut reader = ArgReader::new(&msg.body, raw.fds());
                    if let Ok(wl_output::Event::Name { name: out_name }) =
                        wl_output::Event::decode(msg.header.opcode, &mut reader)
                    {
                        e.insert(out_name);
                    }
                }
            }
            let Some((&output_id, _)) = outputs.iter().find(|(_, n)| n.as_str() == name) else {
                return Err(WaylandCaptureError::OutputNotFound);
            };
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
            (source_id, None, None)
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

    // Retry once if the source resized between session creation and capture (`BUFFER_CONSTRAINTS`).
    for attempt in 0..2 {
        let format = if formats.contains(&wl_shm::format::ARGB8888) {
            wl_shm::format::ARGB8888
        } else if formats.contains(&wl_shm::format::XRGB8888) {
            wl_shm::format::XRGB8888
        } else {
            return Err(WaylandCaptureError::Failed(
                "Fulcrum offered no supported SHM capture format".to_string(),
            ));
        };
        if width == 0 || height == 0 {
            return Err(WaylandCaptureError::Failed(
                "Capture session reported zero size".to_string(),
            ));
        }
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

        let pool_id = raw.alloc_id();
        raw.send(
            shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool_id),
                fd: pool_fd,
                size: pool_size,
            },
            deadline,
        )
        .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        let buffer_id = raw.alloc_id();
        raw.send(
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
        let frame_id = raw.alloc_id();
        raw.send(
            session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame_id) },
            deadline,
        )
        .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        raw.send(
            frame_id,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                buffer: ObjectId(buffer_id),
            },
            deadline,
        )
        .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;
        raw.send(frame_id, ext_image_copy_capture_frame_v1::Request::Capture, deadline)
            .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

        let mut retry_constraints = false;
        let mut frame_result: Option<Result<RawFrame, WaylandCaptureError>> = None;
        while frame_result.is_none() && !retry_constraints {
            let Some(msg) = raw
                .next_event(deadline)
                .map_err(|e| WaylandCaptureError::Failed(e.to_string()))?
            else {
                frame_result = Some(Err(WaylandCaptureError::Failed(
                    "Timed out waiting for capture frame".to_string(),
                )));
                break;
            };
            if msg.header.object == frame_id {
                let mut reader = ArgReader::new(&msg.body, raw.fds());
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
                        frame_result = Some(Ok(RawFrame {
                            width,
                            height,
                            format,
                            pixels,
                            title: captured_title.clone(),
                            app_id: captured_app_id.clone(),
                        }));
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
            } else if msg.header.object == session_id {
                let mut reader = ArgReader::new(&msg.body, raw.fds());
                if let Ok(event) = ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader) {
                    match event {
                        ext_image_copy_capture_session_v1::Event::BufferSize { width: w, height: h } => {
                            width = w;
                            height = h;
                        }
                        ext_image_copy_capture_session_v1::Event::ShmFormat { format: fmt } => {
                            if !formats.contains(&fmt) {
                                formats.push(fmt);
                            }
                        }
                        ext_image_copy_capture_session_v1::Event::Stopped => {
                            frame_result = Some(Err(WaylandCaptureError::SessionStopped));
                        }
                        _ => {}
                    }
                }
            }
        }

        let _ = raw.send(frame_id, ext_image_copy_capture_frame_v1::Request::Destroy, deadline);
        let _ = raw.send(buffer_id, wl_buffer::Request::Destroy, deadline);
        let _ = raw.send(pool_id, wl_shm_pool::Request::Destroy, deadline);

        if let Some(res) = frame_result {
            let _ = raw.send(
                session_id,
                ext_image_copy_capture_session_v1::Request::Destroy,
                deadline,
            );
            let _ = raw.send(source_id, ext_image_capture_source_v1::Request::Destroy, deadline);
            return res;
        }
    }

    let _ = raw.send(
        session_id,
        ext_image_copy_capture_session_v1::Request::Destroy,
        deadline,
    );
    let _ = raw.send(source_id, ext_image_capture_source_v1::Request::Destroy, deadline);
    Err(WaylandCaptureError::Failed(
        "Capture frame failed after buffer constraint retry".to_string(),
    ))
}

/// Converts a raw Wayland SHM capture frame (`ARGB8888` premultiplied or
/// `XRGB8888`) into straight `RGBA8`, optionally crops a logical `zoom` region
/// at native resolution, proportionally downscales to at most
/// [`MAX_CAPTURE_EDGE`] (1920px) on the longest edge, and encodes PNG + base64.
pub fn encode_capture_frame(frame: &RawFrame, crop: Option<LogicalCrop>) -> Result<EncodedCapture, String> {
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
    let png_bytes = encode_png_capped(out_w, out_h, &out_rgba)?;
    let bytes = png_bytes.len();
    let data_base64 = encode_base64(&png_bytes);
    Ok(EncodedCapture {
        width: out_w,
        height: out_h,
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

fn encode_png_with(width: u32, height: u32, rgba: &[u8], compression: png::Compression) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    {
        let mut encoder = png::Encoder::new(&mut out, width, height);
        encoder.set_color(png::ColorType::Rgba);
        encoder.set_depth(png::BitDepth::Eight);
        encoder.set_compression(compression);
        encoder.set_filter(png::Filter::Sub);
        let mut writer = encoder
            .write_header()
            .map_err(|e| format!("PNG header encoding failed: {e}"))?;
        writer
            .write_image_data(rgba)
            .map_err(|e| format!("PNG image encoding failed: {e}"))?;
    }
    Ok(out)
}

fn encode_png_capped(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, String> {
    let mut bytes = encode_png_with(width, height, rgba, png::Compression::Fast)?;
    if bytes.len() > MAX_CAPTURE_PNG_BYTES {
        bytes = encode_png_with(width, height, rgba, png::Compression::Balanced)?;
    }
    if bytes.len() > MAX_CAPTURE_PNG_BYTES {
        return Err(format!(
            "Encoded capture PNG exceeds {} byte limit ({} bytes).",
            MAX_CAPTURE_PNG_BYTES,
            bytes.len()
        ));
    }
    Ok(bytes)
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
}

/// Outcome of one [`CaptureSpec`], classified into Lever's [`FulcrumError`].
#[derive(Debug)]
pub struct CaptureSpecResult {
    pub result: Result<CapturePayload, FulcrumError>,
}

struct WorkerJob {
    id: u64,
    specs: Vec<CaptureSpec>,
}

/// Completed batch returned by [`CaptureWorker::drain`].
pub struct CaptureCompletion {
    pub id: u64,
    pub results: Vec<CaptureSpecResult>,
}

/// Executes Wayland captures, cropping, downscaling, and PNG encoding on a
/// dedicated background thread and wakes Lever's `poll(2)` loop through a
/// non-blocking pipe.
pub struct CaptureWorker {
    tx: Option<mpsc::Sender<WorkerJob>>,
    done: Arc<Mutex<VecDeque<CaptureCompletion>>>,
    wake_read: OwnedFd,
    next_id: AtomicU64,
    thread: Option<JoinHandle<()>>,
}

impl CaptureWorker {
    pub fn start() -> Result<Self, String> {
        let (wake_read, wake_write) = pipe_with(PipeFlags::CLOEXEC | PipeFlags::NONBLOCK)
            .map_err(|e| format!("capture wake pipe failed: {e}"))?;
        let (tx, rx) = mpsc::channel::<WorkerJob>();
        let done: Arc<Mutex<VecDeque<CaptureCompletion>>> = Arc::new(Mutex::new(VecDeque::new()));
        let done_bg = Arc::clone(&done);
        let thread = std::thread::Builder::new()
            .name("lever-capture".to_string())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let mut results = Vec::with_capacity(job.specs.len());
                    for spec in job.specs {
                        let res = run_capture_spec(&spec);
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
        self.tx.as_ref()?.send(WorkerJob { id, specs }).ok()?;
        Some(id)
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

fn classify_capture_refusal(target: &CaptureTarget, snapshot: Option<&DesktopContext>) -> FulcrumError {
    if let Some(ctx) = snapshot {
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

/// Maximum capture edge in Fulcrum (`compositor/src/scene.rs:MAX_CAPTURE_EDGE`).
const MAX_FULCRUM_CAPTURE_EDGE: u64 = 4096;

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

fn run_capture_spec(spec: &CaptureSpec) -> Result<CapturePayload, FulcrumError> {
    let raw = match capture_frame_on_socket(&spec.socket_path, &spec.target, spec.timeout) {
        Ok(frame) => frame,
        Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped)
            if spec.alias_socket_path.is_some() =>
        {
            let alias_path = spec.alias_socket_path.as_ref().unwrap();
            match capture_frame_on_socket(alias_path, &spec.target, spec.timeout) {
                Ok(frame) => frame,
                Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped) => {
                    return Err(classify_capture_refusal(&spec.target, spec.snapshot.as_ref()));
                }
                Err(WaylandCaptureError::OutputNotFound) => {
                    return Err(classify_capture_refusal(&spec.target, spec.snapshot.as_ref()));
                }
                Err(WaylandCaptureError::Failed(msg)) => return Err(FulcrumError::Unavailable(msg)),
            }
        }
        Err(WaylandCaptureError::NotListed | WaylandCaptureError::SessionStopped) => {
            return Err(classify_capture_refusal(&spec.target, spec.snapshot.as_ref()));
        }
        Err(WaylandCaptureError::OutputNotFound) => {
            return Err(classify_capture_refusal(&spec.target, spec.snapshot.as_ref()));
        }
        Err(WaylandCaptureError::Failed(msg)) => return Err(FulcrumError::Unavailable(msg)),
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
            Ok(CapturePayload {
                kind: "window".to_string(),
                target: norm,
                app_id,
                title,
                width: encoded.width,
                height: encoded.height,
                logical_width,
                logical_height,
                scale,
                mime: "image/png".to_string(),
                bytes: encoded.bytes,
                data_base64: encoded.data_base64,
            })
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
            Ok(CapturePayload {
                kind: "display".to_string(),
                target: name.clone(),
                app_id: None,
                title: None,
                width: encoded.width,
                height: encoded.height,
                logical_width: None,
                logical_height: None,
                scale,
                mime: "image/png".to_string(),
                bytes: encoded.bytes,
                data_base64: encoded.data_base64,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fulcrum::decode_base64;
    use rustix::io::pwrite;
    use std::os::unix::net::UnixListener;

    fn decode_png(bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let decoder = png::Decoder::new(std::io::Cursor::new(bytes));
        let mut reader = decoder.read_info().expect("valid PNG header");
        let mut buf = vec![0u8; reader.output_buffer_size().expect("buffer size")];
        let info = reader.next_frame(&mut buf).expect("valid PNG frame");
        buf.truncate(info.buffer_size());
        (info.width, info.height, buf)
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
        let png = decode_base64(&encoded.data_base64).expect("base64");
        assert_eq!(png.len(), encoded.bytes);
        let (dw, dh, rgba) = decode_png(&png);
        assert_eq!((dw, dh), (1920, 1080));
        assert_eq!(&rgba[0..4], &[255, 0, 0, 128]);

        // XRGB8888 ignores garbage alpha byte and produces opaque 255 alpha.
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
        let (_, _, xrgba) = decode_png(&decode_base64(&enc_xrgb.data_base64).unwrap());
        assert_eq!(&xrgba[0..4], &[0x11, 0x22, 0x33, 255]);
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
        let (_, _, rgba) = decode_png(&decode_base64(&zoomed.data_base64).unwrap());
        let center = ((112 * 300 + 150) * 4) as usize;
        assert_eq!(&rgba[center..center + 4], &[0x11, 0xaa, 0x33, 0xff]);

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
        let cap = done[0].results[0].result.as_ref().expect("window capture payload");
        assert_eq!(cap.kind, "window");
        assert_eq!(cap.target, "0x2");
        assert_eq!(cap.title.as_deref(), Some("notes.md"));
        assert_eq!(cap.app_id.as_deref(), Some("com.crowbaros.Editor"));
        assert_eq!((cap.width, cap.height), (16, 12));
        let (_, _, rgba) = decode_png(&decode_base64(&cap.data_base64).unwrap());
        assert_eq!(&rgba[0..4], &[0xee, 0x44, 0x22, 0xff]);

        // Thread beta is not shared window 0x2 -> returns NotShared.
        let job_b = worker
            .submit(vec![CaptureSpec {
                socket_path: sock_b.clone(),
                alias_socket_path: None,
                target: CaptureTarget::Window { id: "0x2".into() },
                crop: None,
                timeout: Duration::from_secs(2),
                snapshot: None,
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
}
