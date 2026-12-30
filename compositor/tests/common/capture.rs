//! Real Wayland clients for Lever's manager socket (`crowbar_agent_manager_v1`)
//! and per-thread capture sockets (`ext_foreign_toplevel_list_v1`,
//! `ext_image_capture_source_v1`, `ext_image_copy_capture_v1`).
#![allow(dead_code, reason = "not all integration binaries use every helper")]

use std::{
    collections::BTreeMap,
    os::fd::OwnedFd,
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

pub(crate) use fulcrum_wire::client::Global;
use fulcrum_wire::{
    ArgReader, ConnectionError, Encode, Incoming, NewId, ObjectId,
    client::{self, Connect, DISPLAY_ID, ProtocolError, Received, SendError, Session},
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_tree_bridge_v1,
            crowbar_agent_tree_update_v1, crowbar_thread_socket_v1,
        },
        crowbar_recorder_v1::crowbar_recorder_source_manager_v1,
        ext_foreign_toplevel_list_v1::{ext_foreign_toplevel_handle_v1, ext_foreign_toplevel_list_v1},
        ext_image_capture_source_v1::{
            ext_foreign_toplevel_image_capture_source_manager_v1, ext_image_capture_source_v1,
            ext_output_image_capture_source_manager_v1,
        },
        ext_image_copy_capture_v1::{
            ext_image_copy_capture_frame_v1, ext_image_copy_capture_manager_v1, ext_image_copy_capture_session_v1,
        },
        wayland::{wl_buffer, wl_callback, wl_display, wl_output, wl_shm, wl_shm_pool},
    },
};
use rustix::{
    fs::{MemfdFlags, ftruncate, memfd_create},
    io::pread,
};

const DEFAULT_TIMEOUT: Duration = super::WAIT;
const FLUSH_SLICE: Duration = Duration::from_millis(50);
const READ_SLICE: Duration = Duration::from_millis(25);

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

fn unsent(error: SendError) -> WireFailure {
    match error {
        SendError::TooLong(error) => panic!("encode wayland message: {error:?}"),
        SendError::Connection(error) => WireFailure::Connection(error),
    }
}

fn protocol_error(error: ProtocolError) -> WireFailure {
    WireFailure::ProtocolError {
        object_id: error.object,
        code: error.code,
        message: error.message,
    }
}

/// Low-level Wayland client connection using `fulcrum-wire`.
pub(crate) struct RawWayland {
    session: Session,
}

impl RawWayland {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        let stream =
            client::connect(path, Connect::Blocking).map_err(|e| WireFailure::Connection(ConnectionError::Io(e)))?;
        let session = Session::new(stream).map_err(|e| WireFailure::Connection(ConnectionError::Io(e)))?;
        let mut raw = Self { session };
        raw.session.get_registry().map_err(unsent)?;
        raw.flush_blocking()?;
        Ok(raw)
    }

    pub(crate) fn alloc_id(&mut self) -> u32 {
        self.session.alloc_id()
    }

    pub(crate) fn globals(&self) -> &[Global] {
        self.session.globals()
    }

    pub(crate) fn send(&mut self, object_id: u32, message: impl Encode) -> Result<(), WireFailure> {
        self.session.queue(object_id, message).map_err(unsent)?;
        self.flush_blocking()
    }

    pub(crate) fn flush_blocking(&mut self) -> Result<(), WireFailure> {
        match self.session.flush_before(Instant::now() + DEFAULT_TIMEOUT, FLUSH_SLICE) {
            Ok(true) => Ok(()),
            Ok(false) => Err(WireFailure::Timeout("flush")),
            Err(error) => Err(self.why_closed(error)),
        }
    }

    /// The protocol error that came before the connection closed, or the
    /// error of the closed connection itself.
    fn why_closed(&mut self, closed: ConnectionError) -> WireFailure {
        while let Ok(Some(msg)) = self.session.next_ready() {
            if let Received::Error(error) = self.session.sort(msg) {
                return protocol_error(error);
            }
        }
        WireFailure::Connection(closed)
    }

    pub(crate) fn next_event(&mut self, timeout: Duration) -> Result<Option<Incoming>, WireFailure> {
        let deadline = Instant::now() + timeout;
        loop {
            let Some(msg) = self.session.next_before(deadline, READ_SLICE)? else {
                return Ok(None);
            };
            match self.session.sort(msg) {
                Received::Error(error) => {
                    return Err(protocol_error(error));
                }
                Received::Handled => {}
                Received::Unreadable(msg, _) | Received::Event(msg) => return Ok(Some(msg)),
            }
        }
    }

    pub(crate) fn bind_global(&mut self, interface: &'static str, max_version: u32) -> Result<u32, WireFailure> {
        let global = self
            .session
            .global(interface)
            .ok_or(WireFailure::MissingGlobal(interface))?;
        let (name, version) = (global.name, global.version.min(max_version));
        self.bind(name, interface, version)
    }

    fn bind(&mut self, name: u32, interface: &'static str, version: u32) -> Result<u32, WireFailure> {
        let id = self.session.bind(name, interface, version).map_err(unsent)?;
        self.flush_blocking()?;
        Ok(id)
    }

    pub(crate) fn fds(&mut self) -> &mut std::collections::VecDeque<OwnedFd> {
        self.session.fds()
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
    pub thread_asks: String,
    allowance_reply: Option<bool>,
    bridge_id: Option<u32>,
    /// What Fulcrum told the tree bridge, in order.
    pub bridge_events: Vec<super::trees::BridgeEvent>,
    updates: BTreeMap<u32, Option<super::trees::UpdateOutcome>>,
}

impl LeverWayland {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        Self::connect_version(path, crowbar_agent_manager_v1::VERSION)
    }

    pub(crate) fn connect_version(path: &Path, version: u32) -> Result<Self, WireFailure> {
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
        let manager_id = raw.bind_global(crowbar_agent_manager_v1::NAME, version)?;
        Ok(Self {
            raw,
            manager_id,
            context_id: None,
            context: super::agent_ops::ContextState::default(),
            closed_sockets: Vec::new(),
            thread_asks: String::new(),
            allowance_reply: None,
            bridge_id: None,
            bridge_events: Vec::new(),
            updates: BTreeMap::new(),
        })
    }

    /// Takes what Fulcrum sent the tree bridge or an update of its own.
    fn handle_tree_event(&mut self, msg: &Incoming) -> bool {
        use super::trees::{BridgeEvent, UpdateOutcome};
        let mut reader = ArgReader::new(&msg.body, self.raw.fds());
        if msg.header.object == self.manager_id {
            match crowbar_agent_manager_v1::Event::decode(msg.header.opcode, &mut reader).unwrap() {
                crowbar_agent_manager_v1::Event::ThreadAsks { threads } => self.thread_asks = threads,
                crowbar_agent_manager_v1::Event::ThreadAllowances { serial, allowed } => {
                    assert_eq!(serial, 17);
                    assert!(allowed <= 1);
                    assert!(self.allowance_reply.replace(allowed == 1).is_none());
                }
            }
            return true;
        }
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
                Ok(crowbar_agent_tree_bridge_v1::Event::Prepare {
                    serial,
                    window_id,
                    stamp,
                    node,
                    action,
                }) => self.bridge_events.push(BridgeEvent::Prepare {
                    serial,
                    window_id,
                    stamp,
                    node,
                    action,
                }),
                Ok(crowbar_agent_tree_bridge_v1::Event::Invoke { serial }) => {
                    self.bridge_events.push(BridgeEvent::Invoke { serial });
                }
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
        let id = self.raw.bind_global(
            crowbar_agent_tree_bridge_v1::NAME,
            crowbar_agent_tree_bridge_v1::VERSION,
        )?;
        self.bridge_id = Some(id);
        self.roundtrip()
    }

    pub(crate) fn tree_reply(&mut self, request: crowbar_agent_tree_bridge_v1::Request) -> Result<(), WireFailure> {
        self.raw.send(self.bridge_id.unwrap(), request)?;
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
        self.give_offered_tree(window_id, nodes, removes, focus, replace, 0)
    }

    pub(crate) fn give_offered_tree(
        &mut self,
        window_id: &str,
        nodes: &[super::trees::TreeNode],
        removes: &[u32],
        focus: u32,
        replace: bool,
        stamp: u32,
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
        if stamp != 0 {
            self.raw
                .send(id, crowbar_agent_tree_update_v1::Request::Offer { stamp })?;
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
            let ctx_id = self
                .raw
                .bind_global(crowbar_agent_context_v1::NAME, crowbar_agent_context_v1::VERSION)?;
            self.context_id = Some(ctx_id);
        }
        self.roundtrip()?;
        Ok(&self.context)
    }

    pub(crate) fn globals(&self) -> Vec<String> {
        let mut names: Vec<String> = self.raw.globals().iter().map(|g| g.interface.clone()).collect();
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

    pub(crate) fn covers(&mut self, caller: &str, target: &str, alias: Option<&str>) -> bool {
        self.check_allowances(caller, target, alias).unwrap();
        self.allowance_reply.take().unwrap()
    }

    pub(crate) fn check_allowances(
        &mut self,
        caller: &str,
        target: &str,
        alias: Option<&str>,
    ) -> Result<(), WireFailure> {
        self.raw.send(
            self.manager_id,
            crowbar_agent_manager_v1::Request::CheckThreadAllowances {
                serial: 17,
                caller: caller.into(),
                target: target.into(),
                pending_alias: alias.map(str::to_owned),
            },
        )?;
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

    pub(crate) fn close_unseen_windows(&mut self, thread_id: &str, windows: &str) -> Result<(), WireFailure> {
        self.raw.send(
            self.manager_id,
            crowbar_agent_manager_v1::Request::CloseUnseenWindows {
                thread_id: thread_id.to_string(),
                windows: windows.to_string(),
            },
        )?;
        self.roundtrip()
    }

    pub(crate) fn close_windows(&mut self, thread_id: &str, windows: &str) -> Result<(), WireFailure> {
        self.raw.send(
            self.manager_id,
            crowbar_agent_manager_v1::Request::CloseWindows {
                thread_id: thread_id.to_string(),
                windows: windows.to_string(),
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
            .globals()
            .iter()
            .filter(|g| g.interface == wl_output::NAME)
            .cloned()
            .collect();
        let mut outputs = BTreeMap::new();
        for g in output_globals {
            let id = raw.bind(g.name, wl_output::NAME, g.version.min(4))?;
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
        let mut names: Vec<String> = self.raw.globals().iter().map(|g| g.interface.clone()).collect();
        names.sort();
        names
    }

    pub(crate) fn bind_new_outputs(&mut self) -> Result<(), WireFailure> {
        let output_globals: Vec<Global> = self
            .raw
            .globals()
            .iter()
            .filter(|g| g.interface == wl_output::NAME)
            .cloned()
            .collect();
        if output_globals.len() > self.outputs.len() {
            for g in output_globals.into_iter().skip(self.outputs.len()) {
                let id = self.raw.bind(g.name, wl_output::NAME, g.version.min(4))?;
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

    pub(crate) fn output_object(&mut self, output_name: &str) -> Result<u32, CaptureFailure> {
        self.roundtrip()?;
        self.bind_new_outputs()?;
        self.outputs
            .iter()
            .find(|(_, name)| name.as_str() == output_name)
            .map(|(&id, _)| id)
            .ok_or(CaptureFailure::OutputNotFound)
    }

    pub(crate) fn open_display_session(&mut self, output_name: &str) -> Result<OpenCaptureSession, CaptureFailure> {
        self.open_display_session_with_options(output_name, 0)
    }

    pub(crate) fn open_display_session_with_options(
        &mut self,
        output_name: &str,
        options: u32,
    ) -> Result<OpenCaptureSession, CaptureFailure> {
        let source_id = self.display_source(output_name)?;
        self.open_session_for_source(source_id, options)
    }

    /// A source for the display `output_name`, for a session to be opened from.
    pub(crate) fn display_source(&mut self, output_name: &str) -> Result<u32, CaptureFailure> {
        let output_id = self.output_object(output_name)?;
        let source_id = self.raw.alloc_id();
        self.raw.send(
            self.output_source_mgr_id,
            ext_output_image_capture_source_manager_v1::Request::CreateSource {
                source: NewId(source_id),
                output: ObjectId(output_id),
            },
        )?;
        Ok(source_id)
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
                        tv_sec = (u64::from(tv_sec_hi) << 32) | u64::from(tv_sec_lo);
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

/// One thing the recorder heard, in the order it came.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Heard {
    Lock(u32),
    Size(u32, (u32, u32)),
    Stopped(u32),
    Damage(u32, (i32, i32, i32, i32)),
    Ready(u32),
    Failed(u32, u32),
    WindowClosed(String),
}

/// A frame the recorder asked for and does not wait on.
pub(crate) struct WaitingFrame {
    pub frame_id: u32,
    buffer_id: u32,
}

/// The person's recorder, on `--recorder-socket`. Its captures are a
/// [`ThreadWayland`]'s, with sources for regions beside them.
pub(crate) struct RecorderWayland {
    pub wayland: ThreadWayland,
    pub manager_id: u32,
}

impl RecorderWayland {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        let mut wayland = ThreadWayland::connect(path)?;
        let manager_id = wayland.raw.bind_global(crowbar_recorder_source_manager_v1::NAME, 1)?;
        Ok(Self { wayland, manager_id })
    }

    pub(crate) fn open_region(
        &mut self,
        output_name: &str,
        region: (i32, i32, i32, i32),
        options: u32,
    ) -> Result<OpenCaptureSession, CaptureFailure> {
        let source_id = self.region_source(output_name, region)?;
        self.wayland.open_session_for_source(source_id, options)
    }

    pub(crate) fn region_source(
        &mut self,
        output_name: &str,
        (x, y, width, height): (i32, i32, i32, i32),
    ) -> Result<u32, CaptureFailure> {
        let output = self.wayland.output_object(output_name)?;
        let source_id = self.wayland.raw.alloc_id();
        self.wayland.raw.send(
            self.manager_id,
            crowbar_recorder_source_manager_v1::Request::CreateRegionSource {
                source: NewId(source_id),
                output: ObjectId(output),
                x,
                y,
                width,
                height,
            },
        )?;
        Ok(source_id)
    }

    pub(crate) fn capture_region(
        &mut self,
        output_name: &str,
        region: (i32, i32, i32, i32),
        options: u32,
    ) -> Result<CapturedFrame, CaptureFailure> {
        let mut session = self.open_region(output_name, region, options)?;
        let frame = self.wayland.take_frame(&mut session);
        let _ = self.wayland.close_session(&session);
        frame
    }

    /// Asks for a frame in a shared-memory buffer, and returns at once.
    pub(crate) fn ask_for_frame(&mut self, session: &OpenCaptureSession) -> Result<WaitingFrame, WireFailure> {
        let (width, height) = (session.width as i32, session.height as i32);
        let bytes = width * height * 4;
        let fd = memfd_create("fulcrum-test-recorder", MemfdFlags::CLOEXEC).unwrap();
        ftruncate(&fd, bytes as u64).unwrap();
        let raw = &mut self.wayland.raw;
        let pool = raw.alloc_id();
        raw.send(
            self.wayland.shm_id,
            wl_shm::Request::CreatePool {
                id: NewId(pool),
                fd,
                size: bytes,
            },
        )?;
        let buffer_id = raw.alloc_id();
        raw.send(
            pool,
            wl_shm_pool::Request::CreateBuffer {
                id: NewId(buffer_id),
                offset: 0,
                width,
                height,
                stride: width * 4,
                format: wl_shm::format::XRGB8888,
            },
        )?;
        raw.send(pool, wl_shm_pool::Request::Destroy)?;
        self.ask_for_frame_in(session, buffer_id)
    }

    /// The same, into a buffer the caller made.
    pub(crate) fn ask_for_frame_in(
        &mut self,
        session: &OpenCaptureSession,
        buffer_id: u32,
    ) -> Result<WaitingFrame, WireFailure> {
        let raw = &mut self.wayland.raw;
        let frame_id = raw.alloc_id();
        raw.send(
            session.session_id,
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame: NewId(frame_id) },
        )?;
        raw.send(
            frame_id,
            ext_image_copy_capture_frame_v1::Request::AttachBuffer {
                buffer: ObjectId(buffer_id),
            },
        )?;
        raw.send(frame_id, ext_image_copy_capture_frame_v1::Request::Capture)?;
        Ok(WaitingFrame { frame_id, buffer_id })
    }

    pub(crate) fn done_with(&mut self, frame: &WaitingFrame) -> Result<(), WireFailure> {
        self.wayland
            .raw
            .send(frame.frame_id, ext_image_copy_capture_frame_v1::Request::Destroy)?;
        self.wayland.raw.send(frame.buffer_id, wl_buffer::Request::Destroy)
    }

    /// Everything heard up to an answer that comes now, in order.
    pub(crate) fn heard(
        &mut self,
        sessions: &[&OpenCaptureSession],
        frames: &[&WaitingFrame],
    ) -> Result<Vec<Heard>, WireFailure> {
        let sync = self.wayland.raw.alloc_id();
        self.wayland
            .raw
            .send(DISPLAY_ID, wl_display::Request::Sync { callback: NewId(sync) })?;
        let mut heard = Vec::new();
        loop {
            let Some(event) = self.wayland.raw.next_event(DEFAULT_TIMEOUT)? else {
                return Err(WireFailure::Timeout("recorder roundtrip"));
            };
            if event.header.object == sync {
                return Ok(heard);
            }
            heard.extend(self.take(&event, sessions, frames));
        }
    }

    /// Reads until `wanted` is heard, and returns all of it.
    pub(crate) fn hear_until(
        &mut self,
        sessions: &[&OpenCaptureSession],
        frames: &[&WaitingFrame],
        wanted: impl Fn(&Heard) -> bool,
    ) -> Result<Vec<Heard>, WireFailure> {
        let mut heard = Vec::new();
        loop {
            let Some(event) = self.wayland.raw.next_event(DEFAULT_TIMEOUT)? else {
                return Err(WireFailure::Timeout("what the recorder waits for"));
            };
            if let Some(one) = self.take(&event, sessions, frames) {
                let found = wanted(&one);
                heard.push(one);
                if found {
                    return Ok(heard);
                }
            }
        }
    }

    fn take(&mut self, event: &Incoming, sessions: &[&OpenCaptureSession], frames: &[&WaitingFrame]) -> Option<Heard> {
        let object = event.header.object;
        let mut args = ArgReader::new(&event.body, self.wayland.raw.fds());
        if object == self.manager_id {
            let crowbar_recorder_source_manager_v1::Event::LockState { state } =
                crowbar_recorder_source_manager_v1::Event::decode(event.header.opcode, &mut args).unwrap();
            return Some(Heard::Lock(state));
        }
        if sessions.iter().any(|session| session.session_id == object) {
            return match ext_image_copy_capture_session_v1::Event::decode(event.header.opcode, &mut args).unwrap() {
                ext_image_copy_capture_session_v1::Event::BufferSize { width, height } => {
                    Some(Heard::Size(object, (width, height)))
                }
                ext_image_copy_capture_session_v1::Event::Stopped => Some(Heard::Stopped(object)),
                _ => None,
            };
        }
        if frames.iter().any(|frame| frame.frame_id == object) {
            return match ext_image_copy_capture_frame_v1::Event::decode(event.header.opcode, &mut args).unwrap() {
                ext_image_copy_capture_frame_v1::Event::Damage { x, y, width, height } => {
                    Some(Heard::Damage(object, (x, y, width, height)))
                }
                ext_image_copy_capture_frame_v1::Event::Ready => Some(Heard::Ready(object)),
                ext_image_copy_capture_frame_v1::Event::Failed { reason } => Some(Heard::Failed(object, reason)),
                _ => None,
            };
        }
        let was_open = self.wayland.toplevels.get(&object).is_some_and(|window| !window.closed);
        self.wayland.handle_shared_event(event);
        let window = self.wayland.toplevels.get(&object)?;
        (was_open && window.closed).then(|| Heard::WindowClosed(window.identifier.clone().unwrap_or_default()))
    }
}
