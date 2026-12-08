//! Real Wayland clients for Lever's manager socket (`crowbar_agent_manager_v1`)
//! and per-thread capture sockets (`ext_foreign_toplevel_list_v1`,
//! `ext_image_capture_source_v1`, `ext_image_copy_capture_v1`).
#![allow(dead_code, reason = "not all integration binaries use every helper")]

use std::{
    collections::BTreeMap,
    os::{fd::OwnedFd, unix::net::UnixStream},
    path::{Path, PathBuf},
    time::{Duration, Instant},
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
    io::pread,
};

const DISPLAY_ID: u32 = 1;
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone)]
pub(crate) struct Global {
    pub name: u32,
    pub interface: String,
    pub version: u32,
}

#[derive(Debug)]
pub(crate) enum WireFailure {
    Connection(ConnectionError),
    ProtocolError { object_id: u32, code: u32, message: String },
    Timeout(&'static str),
    MissingGlobal(&'static str),
}

impl From<ConnectionError> for WireFailure {
    fn from(error: ConnectionError) -> Self {
        Self::Connection(error)
    }
}

/// Low-level Wayland client connection using `fulcrum-wire`.
pub(crate) struct RawWayland {
    conn: Connection,
    next_id: u32,
    registry_id: u32,
    pub globals: Vec<Global>,
}

impl RawWayland {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        let stream = UnixStream::connect(path).map_err(|e| WireFailure::Connection(ConnectionError::Io(e)))?;
        let conn = Connection::new(stream).map_err(|e| WireFailure::Connection(ConnectionError::Io(e)))?;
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
        )?;
        Ok(raw)
    }

    pub(crate) fn alloc_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    pub(crate) fn send(&mut self, object_id: u32, message: impl Encode) -> Result<(), WireFailure> {
        let mut writer = ArgWriter::default();
        let opcode = message.opcode();
        message.encode(&mut writer);
        let (bytes, fds) = writer.finish(object_id, opcode).expect("encode wayland message");
        self.conn.queue(bytes, fds)?;
        self.flush_blocking()
    }

    pub(crate) fn flush_blocking(&mut self) -> Result<(), WireFailure> {
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        while !self.conn.flush()? {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("flush"));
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

    pub(crate) fn next_event(&mut self, timeout: Duration) -> Result<Option<Incoming>, WireFailure> {
        let deadline = Instant::now() + timeout;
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
                                return Err(WireFailure::ProtocolError {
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

    pub(crate) fn bind_global(&mut self, interface: &'static str, max_version: u32) -> Result<u32, WireFailure> {
        let global = self
            .globals
            .iter()
            .find(|g| g.interface == interface)
            .cloned()
            .ok_or(WireFailure::MissingGlobal(interface))?;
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
        )?;
        Ok(id)
    }

    pub(crate) fn fds(&mut self) -> &mut std::collections::VecDeque<OwnedFd> {
        self.conn.fds()
    }
}

/// Handle for a per-thread socket created on Lever's Wayland manager connection.
#[derive(Debug, Clone)]
pub(crate) struct ThreadSocket {
    pub object_id: u32,
    pub path: PathBuf,
}

/// Lever's manager connection on `--agent-wayland-socket`.
pub(crate) struct LeverWayland {
    raw: RawWayland,
    manager_id: u32,
    context_id: Option<u32>,
    pub context: super::agent_ops::ContextState,
    pub closed_sockets: Vec<u32>,
    bridge_id: Option<u32>,
    /// What Fulcrum told the tree bridge, in order.
    pub bridge_events: Vec<super::trees::BridgeEvent>,
    updates: BTreeMap<u32, Option<super::trees::UpdateOutcome>>,
}

impl LeverWayland {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        let mut raw = RawWayland::connect(path)?;
        let sync_id = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        loop {
            let Some(msg) = raw.next_event(DEFAULT_TIMEOUT)? else {
                return Err(WireFailure::Timeout("lever initial roundtrip"));
            };
            if msg.header.object == sync_id {
                break;
            }
        }
        let manager_id = raw.bind_global(crowbar_agent_manager_v1::NAME, 1)?;
        Ok(Self {
            raw,
            manager_id,
            context_id: None,
            context: super::agent_ops::ContextState::default(),
            closed_sockets: Vec::new(),
            bridge_id: None,
            bridge_events: Vec::new(),
            updates: BTreeMap::new(),
        })
    }

    /// Takes what Fulcrum sent the tree bridge or an update of its own.
    fn handle_tree_event(&mut self, msg: &Incoming) -> bool {
        use super::trees::{BridgeEvent, UpdateOutcome};
        let mut reader = ArgReader::new(&msg.body, self.raw.fds());
        if self.bridge_id == Some(msg.header.object) {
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
                }) => self.bridge_events.push(BridgeEvent::Watch {
                    window_id,
                    pid,
                    title,
                    alike,
                    geometry: (x, y, width, height),
                    surface: (surface_width, surface_height),
                }),
                Ok(crowbar_agent_tree_bridge_v1::Event::Unwatch { window_id }) => {
                    self.bridge_events.push(BridgeEvent::Unwatch { window_id });
                }
                Err(_) => {}
            }
            return true;
        }
        if let Some(slot) = self.updates.get_mut(&msg.header.object) {
            match crowbar_agent_tree_update_v1::Event::decode(msg.header.opcode, &mut reader) {
                Ok(crowbar_agent_tree_update_v1::Event::Applied { nodes }) => {
                    *slot = Some(UpdateOutcome::Applied(nodes));
                }
                Ok(crowbar_agent_tree_update_v1::Event::Refused { reason, message }) => {
                    *slot = Some(UpdateOutcome::Refused(reason, message));
                }
                Err(_) => {}
            }
            return true;
        }
        false
    }

    /// Binds `crowbar_agent_tree_bridge_v1`, as Lever's bridge does.
    pub(crate) fn bind_tree_bridge(&mut self) -> Result<(), WireFailure> {
        let id = self.raw.bind_global(crowbar_agent_tree_bridge_v1::NAME, 1)?;
        self.bridge_id = Some(id);
        self.roundtrip()
    }

    /// Destroys the tree bridge.
    pub(crate) fn unbind_tree_bridge(&mut self) -> Result<(), WireFailure> {
        if let Some(id) = self.bridge_id.take() {
            self.raw.send(id, crowbar_agent_tree_bridge_v1::Request::Destroy)?;
        }
        self.roundtrip()
    }

    /// What Fulcrum has told the bridge since this was last asked.
    pub(crate) fn take_bridge_events(&mut self) -> Result<Vec<super::trees::BridgeEvent>, WireFailure> {
        self.roundtrip()?;
        Ok(std::mem::take(&mut self.bridge_events))
    }

    /// Gives Fulcrum one change to `window_id`'s tree, and its answer.
    pub(crate) fn give_tree(
        &mut self,
        window_id: &str,
        nodes: &[super::trees::TreeNode],
        removes: &[u32],
        focus: u32,
    ) -> Result<super::trees::UpdateOutcome, WireFailure> {
        self.give_tree_with(window_id, nodes, removes, focus, false)
    }

    /// As `give_tree`, with the change marked as the whole tree when `replace`.
    pub(crate) fn give_tree_with(
        &mut self,
        window_id: &str,
        nodes: &[super::trees::TreeNode],
        removes: &[u32],
        focus: u32,
        replace: bool,
    ) -> Result<super::trees::UpdateOutcome, WireFailure> {
        let bridge = self
            .bridge_id
            .ok_or(WireFailure::MissingGlobal("tree bridge not bound"))?;
        let id = self.raw.alloc_id();
        self.raw.send(
            bridge,
            crowbar_agent_tree_bridge_v1::Request::Update {
                id: NewId(id),
                window_id: window_id.to_string(),
            },
        )?;
        self.updates.insert(id, None);
        if replace {
            self.raw.send(id, crowbar_agent_tree_update_v1::Request::Replace)?;
        }
        for remove in removes {
            self.raw
                .send(id, crowbar_agent_tree_update_v1::Request::Remove { id: *remove })?;
        }
        for (count, node) in nodes.iter().enumerate() {
            self.raw.send(id, node.request())?;
            // Keep what waits for Fulcrum within the connection's bound.
            if count % 64 == 63 {
                self.raw.flush_blocking()?;
            }
        }
        self.raw
            .send(id, crowbar_agent_tree_update_v1::Request::Commit { focus })?;
        self.roundtrip()?;
        let outcome = self
            .updates
            .remove(&id)
            .flatten()
            .ok_or(WireFailure::Timeout("tree update answer"))?;
        self.raw.send(id, crowbar_agent_tree_update_v1::Request::Destroy)?;
        Ok(outcome)
    }

    /// Starts a change to `window_id`'s tree and leaves it open, as a send
    /// that did not go whole does.
    pub(crate) fn abandon_tree_update(
        &mut self,
        window_id: &str,
        node: &super::trees::TreeNode,
    ) -> Result<u32, WireFailure> {
        let bridge = self
            .bridge_id
            .ok_or(WireFailure::MissingGlobal("tree bridge not bound"))?;
        let id = self.raw.alloc_id();
        self.raw.send(
            bridge,
            crowbar_agent_tree_bridge_v1::Request::Update {
                id: NewId(id),
                window_id: window_id.to_string(),
            },
        )?;
        self.raw.send(id, node.request())?;
        self.roundtrip()?;
        Ok(id)
    }

    /// Commits a change left open, and gives Fulcrum's answer.
    pub(crate) fn commit_tree_update(&mut self, id: u32) -> Result<super::trees::UpdateOutcome, WireFailure> {
        self.updates.insert(id, None);
        self.raw
            .send(id, crowbar_agent_tree_update_v1::Request::Commit { focus: 0 })?;
        self.roundtrip()?;
        self.updates
            .remove(&id)
            .flatten()
            .ok_or(WireFailure::Timeout("tree update answer"))
    }

    /// Tells Fulcrum no tree can be read for `window_id`.
    pub(crate) fn tree_unavailable(&mut self, window_id: &str, message: &str) -> Result<(), WireFailure> {
        let bridge = self
            .bridge_id
            .ok_or(WireFailure::MissingGlobal("tree bridge not bound"))?;
        self.raw.send(
            bridge,
            crowbar_agent_tree_bridge_v1::Request::Unavailable {
                window_id: window_id.to_string(),
                message: message.to_string(),
            },
        )?;
        self.roundtrip()
    }

    pub(crate) fn desktop_context(&mut self) -> Result<&super::agent_ops::ContextState, WireFailure> {
        if let Some(ctx_id) = self.context_id {
            self.raw.send(ctx_id, crowbar_agent_context_v1::Request::Refresh)?;
        } else {
            let ctx_id = self.raw.bind_global(crowbar_agent_context_v1::NAME, 1)?;
            self.context_id = Some(ctx_id);
        }
        self.roundtrip()?;
        Ok(&self.context)
    }

    pub(crate) fn globals(&self) -> Vec<String> {
        let mut names: Vec<String> = self.raw.globals.iter().map(|g| g.interface.clone()).collect();
        names.sort();
        names
    }

    pub(crate) fn create_thread_socket(
        &mut self,
        thread_id: &str,
    ) -> Result<ThreadSocket, Result<String, WireFailure>> {
        let obj_id = self.raw.alloc_id();
        self.raw
            .send(
                self.manager_id,
                crowbar_agent_manager_v1::Request::CreateThreadSocket {
                    id: NewId(obj_id),
                    thread_id: thread_id.to_string(),
                },
            )
            .map_err(Err)?;
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(Err(WireFailure::Timeout("create_thread_socket")));
            }
            let Some(msg) = self.raw.next_event(deadline - now).map_err(Err)? else {
                return Err(Err(WireFailure::Timeout("create_thread_socket")));
            };
            if msg.header.object == obj_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let event = crowbar_thread_socket_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| Err(WireFailure::Connection(ConnectionError::Decode(e))))?;
                match event {
                    crowbar_thread_socket_v1::Event::Ready { path } => {
                        return Ok(ThreadSocket {
                            object_id: obj_id,
                            path: PathBuf::from(path),
                        });
                    }
                    crowbar_thread_socket_v1::Event::Failed { reason } => {
                        return Err(Ok(reason));
                    }
                    crowbar_thread_socket_v1::Event::Closed => {
                        self.closed_sockets.push(obj_id);
                    }
                }
            } else if self.context_id == Some(msg.header.object) {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(ev) = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader) {
                    self.context.apply(ev);
                }
            } else {
                self.handle_tree_event(&msg);
            }
        }
    }

    pub(crate) fn destroy_thread_socket(&mut self, socket: &ThreadSocket) -> Result<(), WireFailure> {
        self.raw
            .send(socket.object_id, crowbar_thread_socket_v1::Request::Destroy)?;
        self.roundtrip()
    }

    pub(crate) fn end_turn(&mut self, thread_id: &str) -> Result<(), WireFailure> {
        self.raw.send(
            self.manager_id,
            crowbar_agent_manager_v1::Request::EndTurn {
                thread_id: thread_id.to_string(),
            },
        )?;
        self.roundtrip()
    }

    pub(crate) fn revoke_thread_shares(&mut self, thread_id: &str) -> Result<(), WireFailure> {
        self.raw.send(
            self.manager_id,
            crowbar_agent_manager_v1::Request::RevokeThreadShares {
                thread_id: thread_id.to_string(),
            },
        )?;
        self.roundtrip()
    }

    pub(crate) fn roundtrip(&mut self) -> Result<(), WireFailure> {
        let sync_id = self.raw.alloc_id();
        self.raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("lever roundtrip"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("lever roundtrip"));
            };
            if msg.header.object == sync_id {
                return Ok(());
            }
            if self.handle_tree_event(&msg) {
                continue;
            }
            if self.context_id == Some(msg.header.object) {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(ev) = crowbar_agent_context_v1::Event::decode(msg.header.opcode, &mut reader) {
                    self.context.apply(ev);
                }
                continue;
            }
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            if let Ok(crowbar_thread_socket_v1::Event::Closed) =
                crowbar_thread_socket_v1::Event::decode(msg.header.opcode, &mut reader)
            {
                self.closed_sockets.push(msg.header.object);
            }
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct ToplevelInfo {
    pub object_id: u32,
    pub identifier: Option<String>,
    pub title: Option<String>,
    pub app_id: Option<String>,
    pub done: bool,
    pub closed: bool,
}

#[derive(Debug)]
pub(crate) struct CapturedFrame {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub pixels: Vec<u8>,
    pub damage: Vec<(i32, i32, i32, i32)>,
    pub transform: u32,
    pub tv_sec: u64,
    pub tv_nsec: u32,
}

impl CapturedFrame {
    /// Returns `[r, g, b, a]` at `(x, y)`.
    pub(crate) fn pixel_rgba(&self, x: u32, y: u32) -> [u8; 4] {
        let stride = self.width as usize * 4;
        let offset = y as usize * stride + x as usize * 4;
        let b = self.pixels[offset];
        let g = self.pixels[offset + 1];
        let r = self.pixels[offset + 2];
        let a = if self.format == wl_shm::format::XRGB8888 {
            255
        } else {
            self.pixels[offset + 3]
        };
        [r, g, b, a]
    }
}

#[derive(Debug)]
pub(crate) enum CaptureFailure {
    Wire(WireFailure),
    NotListed,
    OutputNotFound,
    SessionStopped,
    FrameFailed(u32),
}

impl From<WireFailure> for CaptureFailure {
    fn from(error: WireFailure) -> Self {
        Self::Wire(error)
    }
}

#[derive(Debug)]
pub(crate) struct OpenCaptureSession {
    pub source_id: u32,
    pub session_id: u32,
    pub width: u32,
    pub height: u32,
    pub shm_formats: Vec<u32>,
    pub dmabuf_device: Option<Vec<u8>>,
    pub dmabuf_formats: Vec<(u32, Vec<u64>)>,
    pub stopped: bool,
}

/// A capture client connected to one thread's Wayland socket.
pub(crate) struct ThreadWayland {
    pub raw: RawWayland,
    pub shm_id: u32,
    pub toplevel_list_id: u32,
    pub output_source_mgr_id: u32,
    pub toplevel_source_mgr_id: u32,
    pub capture_mgr_id: u32,
    pub outputs: BTreeMap<u32, String>,
    pub toplevels: BTreeMap<u32, ToplevelInfo>,
    pub list_finished: bool,
}

impl ThreadWayland {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        let mut raw = RawWayland::connect(path)?;
        let sync_id = raw.alloc_id();
        raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        loop {
            let Some(msg) = raw.next_event(DEFAULT_TIMEOUT)? else {
                return Err(WireFailure::Timeout("thread initial roundtrip"));
            };
            if msg.header.object == sync_id {
                break;
            }
        }
        let shm_id = raw.bind_global(wl_shm::NAME, 1)?;
        let toplevel_list_id = raw.bind_global(ext_foreign_toplevel_list_v1::NAME, 1)?;
        let output_source_mgr_id = raw.bind_global(ext_output_image_capture_source_manager_v1::NAME, 1)?;
        let toplevel_source_mgr_id = raw.bind_global(ext_foreign_toplevel_image_capture_source_manager_v1::NAME, 1)?;
        let capture_mgr_id = raw.bind_global(ext_image_copy_capture_manager_v1::NAME, 1)?;

        let output_globals: Vec<Global> = raw
            .globals
            .iter()
            .filter(|g| g.interface == wl_output::NAME)
            .cloned()
            .collect();
        let mut outputs = BTreeMap::new();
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
            )?;
            outputs.insert(id, String::new());
        }

        let mut client = Self {
            raw,
            shm_id,
            toplevel_list_id,
            output_source_mgr_id,
            toplevel_source_mgr_id,
            capture_mgr_id,
            outputs,
            toplevels: BTreeMap::new(),
            list_finished: false,
        };
        client.roundtrip()?;
        Ok(client)
    }

    pub(crate) fn globals(&self) -> Vec<String> {
        let mut names: Vec<String> = self.raw.globals.iter().map(|g| g.interface.clone()).collect();
        names.sort();
        names
    }

    pub(crate) fn bind_new_outputs(&mut self) -> Result<(), WireFailure> {
        let output_globals: Vec<Global> = self
            .raw
            .globals
            .iter()
            .filter(|g| g.interface == wl_output::NAME)
            .cloned()
            .collect();
        if output_globals.len() > self.outputs.len() {
            for g in output_globals.into_iter().skip(self.outputs.len()) {
                let id = self.raw.alloc_id();
                self.raw.send(
                    self.raw.registry_id,
                    wl_registry::Request::Bind {
                        name: g.name,
                        id: DynamicNewId {
                            interface: g.interface,
                            version: g.version.min(4),
                            id,
                        },
                    },
                )?;
                self.outputs.insert(id, String::new());
            }
            self.roundtrip()?;
        }
        Ok(())
    }

    pub(crate) fn handle_shared_event(&mut self, msg: &Incoming) -> bool {
        let obj = msg.header.object;
        if self.outputs.contains_key(&obj) {
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            if let Ok(wl_output::Event::Name { name }) = wl_output::Event::decode(msg.header.opcode, &mut reader) {
                self.outputs.insert(obj, name);
            }
            return true;
        }
        if obj == self.toplevel_list_id {
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            if let Ok(event) = ext_foreign_toplevel_list_v1::Event::decode(msg.header.opcode, &mut reader) {
                match event {
                    ext_foreign_toplevel_list_v1::Event::Toplevel { toplevel } => {
                        self.toplevels.insert(
                            toplevel.0,
                            ToplevelInfo {
                                object_id: toplevel.0,
                                identifier: None,
                                title: None,
                                app_id: None,
                                done: false,
                                closed: false,
                            },
                        );
                    }
                    ext_foreign_toplevel_list_v1::Event::Finished => {
                        self.list_finished = true;
                    }
                }
            }
            return true;
        }
        if let Some(info) = self.toplevels.get_mut(&obj) {
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            if let Ok(event) = ext_foreign_toplevel_handle_v1::Event::decode(msg.header.opcode, &mut reader) {
                match event {
                    ext_foreign_toplevel_handle_v1::Event::Identifier { identifier } => {
                        info.identifier = Some(identifier);
                    }
                    ext_foreign_toplevel_handle_v1::Event::Title { title } => {
                        info.title = Some(title);
                    }
                    ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                        info.app_id = Some(app_id);
                    }
                    ext_foreign_toplevel_handle_v1::Event::Done => {
                        info.done = true;
                    }
                    ext_foreign_toplevel_handle_v1::Event::Closed => {
                        info.closed = true;
                    }
                }
            }
            return true;
        }
        false
    }

    pub(crate) fn roundtrip(&mut self) -> Result<(), WireFailure> {
        let sync_id = self.raw.alloc_id();
        self.raw.send(
            DISPLAY_ID,
            wl_display::Request::Sync {
                callback: NewId(sync_id),
            },
        )?;
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(WireFailure::Timeout("thread roundtrip"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("thread roundtrip"));
            };
            if msg.header.object == sync_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let _ = wl_callback::Event::decode(msg.header.opcode, &mut reader);
                return Ok(());
            }
            self.handle_shared_event(&msg);
        }
    }

    pub(crate) fn visible_window_ids(&mut self) -> Result<Vec<String>, WireFailure> {
        self.roundtrip()?;
        let mut ids: Vec<String> = self
            .toplevels
            .values()
            .filter(|t| !t.closed && t.done)
            .filter_map(|t| t.identifier.clone())
            .collect();
        ids.sort();
        Ok(ids)
    }

    pub(crate) fn toplevel_by_id(&self, window_id: &str) -> Option<&ToplevelInfo> {
        self.toplevels
            .values()
            .find(|t| !t.closed && t.identifier.as_deref() == Some(window_id))
    }

    pub(crate) fn open_window_session(&mut self, window_id: &str) -> Result<OpenCaptureSession, CaptureFailure> {
        self.open_window_session_with_options(window_id, 0)
    }

    pub(crate) fn open_window_session_with_options(
        &mut self,
        window_id: &str,
        options: u32,
    ) -> Result<OpenCaptureSession, CaptureFailure> {
        self.roundtrip()?;
        let Some(handle_id) = self.toplevel_by_id(window_id).map(|t| t.object_id) else {
            return Err(CaptureFailure::NotListed);
        };
        let source_id = self.raw.alloc_id();
        self.raw.send(
            self.toplevel_source_mgr_id,
            ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
                source: NewId(source_id),
                toplevel_handle: ObjectId(handle_id),
            },
        )?;
        self.open_session_for_source(source_id, options)
    }

    pub(crate) fn open_display_session(&mut self, output_name: &str) -> Result<OpenCaptureSession, CaptureFailure> {
        self.roundtrip()?;
        self.bind_new_outputs()?;
        let Some((&output_id, _)) = self.outputs.iter().find(|(_, name)| name.as_str() == output_name) else {
            return Err(CaptureFailure::OutputNotFound);
        };
        let source_id = self.raw.alloc_id();
        self.raw.send(
            self.output_source_mgr_id,
            ext_output_image_capture_source_manager_v1::Request::CreateSource {
                source: NewId(source_id),
                output: ObjectId(output_id),
            },
        )?;
        self.open_session_for_source(source_id, 0)
    }

    pub(crate) fn open_session_for_source(
        &mut self,
        source_id: u32,
        options: u32,
    ) -> Result<OpenCaptureSession, CaptureFailure> {
        let session_id = self.raw.alloc_id();
        self.raw.send(
            self.capture_mgr_id,
            ext_image_copy_capture_manager_v1::Request::CreateSession {
                session: NewId(session_id),
                source: ObjectId(source_id),
                options,
            },
        )?;
        let mut session = OpenCaptureSession {
            source_id,
            session_id,
            width: 0,
            height: 0,
            shm_formats: Vec::new(),
            dmabuf_device: None,
            dmabuf_formats: Vec::new(),
            stopped: false,
        };
        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        loop {
            let now = Instant::now();
            if now >= deadline {
                return Err(CaptureFailure::Wire(WireFailure::Timeout("session constraints")));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(CaptureFailure::Wire(WireFailure::Timeout("session constraints")));
            };
            if msg.header.object == session_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let event = ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
                match event {
                    ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                        session.width = width;
                        session.height = height;
                    }
                    ext_image_copy_capture_session_v1::Event::ShmFormat { format } => {
                        session.shm_formats.push(format);
                    }
                    ext_image_copy_capture_session_v1::Event::DmabufDevice { device } => {
                        session.dmabuf_device = Some(device);
                    }
                    ext_image_copy_capture_session_v1::Event::DmabufFormat { format, modifiers } => {
                        let mods: Vec<u64> = modifiers
                            .as_chunks::<8>()
                            .0
                            .iter()
                            .copied()
                            .map(u64::from_ne_bytes)
                            .collect();
                        session.dmabuf_formats.push((format, mods));
                    }
                    ext_image_copy_capture_session_v1::Event::Done => return Ok(session),
                    ext_image_copy_capture_session_v1::Event::Stopped => {
                        session.stopped = true;
                        let _ = self.close_session(&session);
                        return Err(CaptureFailure::SessionStopped);
                    }
                }
            } else {
                self.handle_shared_event(&msg);
            }
        }
    }

    pub(crate) fn take_frame_format(
        &mut self,
        session: &mut OpenCaptureSession,
        format: u32,
    ) -> Result<CapturedFrame, CaptureFailure> {
        if session.stopped {
            return Err(CaptureFailure::SessionStopped);
        }
        let width = session.width;
        let height = session.height;
        let stride = width * 4;
        let byte_len = (stride as usize) * (height as usize);
        let fd = memfd_create("fulcrum-test-capture", MemfdFlags::CLOEXEC)
            .map_err(|e| WireFailure::Connection(ConnectionError::Io(e.into())))?;
        ftruncate(&fd, byte_len as u64).map_err(|e| WireFailure::Connection(ConnectionError::Io(e.into())))?;
        let pool_fd = fd
            .try_clone()
            .map_err(|e| WireFailure::Connection(ConnectionError::Io(e)))?;

        let pool_id = self.raw.alloc_id();
        self.raw.send(
            self.shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool_id),
                fd: pool_fd,
                size: byte_len as i32,
            },
        )?;
        let buffer_id = self.raw.alloc_id();
        self.raw.send(
            pool_id,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(buffer_id),
                offset: 0,
                width: width as i32,
                height: height as i32,
                stride: stride as i32,
                format,
            },
        )?;
        let frame_id = self.raw.alloc_id();
        self.raw.send(
            session.session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame_id) },
        )?;
        self.raw.send(
            frame_id,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                buffer: ObjectId(buffer_id),
            },
        )?;
        self.raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Capture)?;

        let mut damage = Vec::new();
        let mut transform = 0u32;
        let mut tv_sec = 0u64;
        let mut tv_nsec = 0u32;

        let deadline = Instant::now() + DEFAULT_TIMEOUT;
        let result = loop {
            let now = Instant::now();
            if now >= deadline {
                break Err(CaptureFailure::Wire(WireFailure::Timeout("capture frame")));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                break Err(CaptureFailure::Wire(WireFailure::Timeout("capture frame")));
            };
            if msg.header.object == frame_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                let event = ext_image_copy_capture_frame_v1::Event::decode(msg.header.opcode, &mut reader)
                    .map_err(|e| WireFailure::Connection(ConnectionError::Decode(e)))?;
                match event {
                    ext_image_copy_capture_frame_v1::Event::Transform { transform: t } => transform = t,
                    ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => {
                        damage.push((x, y, width, height));
                    }
                    ext_image_copy_capture_frame_v1::Event::PresentationTime {
                        tv_sec_hi,
                        tv_sec_lo,
                        tv_nsec: nsec,
                    } => {
                        tv_sec = ((tv_sec_hi as u64) << 32) | (tv_sec_lo as u64);
                        tv_nsec = nsec;
                    }
                    ext_image_copy_capture_frame_v1::Event::Ready => {
                        let mut pixels = vec![0u8; byte_len];
                        let mut read = 0usize;
                        while read < byte_len {
                            let n = pread(&fd, &mut pixels[read..], read as u64)
                                .map_err(|e| WireFailure::Connection(ConnectionError::Io(e.into())))?;
                            if n == 0 {
                                break;
                            }
                            read += n;
                        }
                        break Ok(CapturedFrame {
                            width,
                            height,
                            format,
                            pixels,
                            damage,
                            transform,
                            tv_sec,
                            tv_nsec,
                        });
                    }
                    ext_image_copy_capture_frame_v1::Event::Failed { reason } => {
                        break Err(CaptureFailure::FrameFailed(reason));
                    }
                }
            } else if msg.header.object == session.session_id {
                let mut reader = ArgReader::new(&msg.body, self.raw.fds());
                if let Ok(event) = ext_image_copy_capture_session_v1::Event::decode(msg.header.opcode, &mut reader) {
                    match event {
                        ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                            session.width = width;
                            session.height = height;
                        }
                        ext_image_copy_capture_session_v1::Event::Stopped => {
                            session.stopped = true;
                        }
                        _ => {}
                    }
                }
            } else {
                self.handle_shared_event(&msg);
            }
        };

        let _ = self
            .raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Destroy);
        let _ = self.raw.send(buffer_id, wl_buffer::Request::Destroy);
        let _ = self.raw.send(pool_id, wl_shm_pool::Request::Destroy);
        result
    }

    pub(crate) fn take_frame(&mut self, session: &mut OpenCaptureSession) -> Result<CapturedFrame, CaptureFailure> {
        let format = if session.shm_formats.contains(&wl_shm::format::ARGB8888) {
            wl_shm::format::ARGB8888
        } else {
            *session.shm_formats.first().unwrap_or(&wl_shm::format::ARGB8888)
        };
        self.take_frame_format(session, format)
    }

    pub(crate) fn close_session(&mut self, session: &OpenCaptureSession) -> Result<(), WireFailure> {
        self.raw
            .send(session.session_id, ext_image_copy_capture_session_v1::Request::Destroy)?;
        self.raw
            .send(session.source_id, ext_image_capture_source_v1::Request::Destroy)?;
        Ok(())
    }

    pub(crate) fn capture_window(&mut self, window_id: &str) -> Result<CapturedFrame, CaptureFailure> {
        let mut session = self.open_window_session(window_id)?;
        let res = self.take_frame(&mut session);
        let _ = self.close_session(&session);
        res
    }

    pub(crate) fn capture_display(&mut self, output_name: &str) -> Result<CapturedFrame, CaptureFailure> {
        let mut session = self.open_display_session(output_name)?;
        let res = self.take_frame(&mut session);
        let _ = self.close_session(&session);
        res
    }
}
