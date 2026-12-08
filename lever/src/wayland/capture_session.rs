//! `ext-image-copy-capture-v1` capture sessions, `wl_shm` pools, and damage caching.

use super::wire::{DISPLAY_ID, Global, RawWayland};
use crate::fulcrum::{CapturePayload, normalize_window_id};
use fulcrum_wire::{
    ArgReader, DynamicNewId, NewId, ObjectId,
    protocol::{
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
    fs::{MemfdFlags, ftruncate, memfd_create},
    io::pread,
};
use std::{
    collections::{BTreeMap, HashMap},
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const MAX_RAW_CAPTURE_BYTES: usize = 256 * 1024 * 1024;

/// Which surface or output to capture on a thread's Wayland socket.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) enum CaptureTarget {
    Window { id: String },
    Display { name: String },
}

/// Metadata returned when Fulcrum's damage says a target has not changed since
/// this thread's last capture of it (ADR 0047, #538).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct UnchangedCapture {
    pub kind: String,
    pub target: String,
    pub app_id: Option<String>,
    pub title: Option<String>,
}

/// Outcome of a Wayland capture request: either a newly encoded image or a
/// confirmation from Fulcrum's damage that the target has not changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CaptureOutcome {
    Captured(CapturePayload),
    Unchanged(UnchangedCapture),
}

/// Logical crop rectangle for `zoom`, mapped against the window's logical size
/// onto native physical pixels before `MAX_CAPTURE_EDGE` downscaling.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct LogicalCrop {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub logical_width: u32,
    pub logical_height: u32,
}

/// Unencoded frame read from Fulcrum's SHM buffer over `ext-image-copy-capture-v1`.
#[derive(Debug, Clone)]
pub(crate) struct RawFrame {
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub pixels: Vec<u8>,
    pub title: Option<String>,
    pub app_id: Option<String>,
}

/// Scaled and encoded capture frame ready for MCP or prompt delivery.
#[derive(Debug, Clone)]
pub(crate) struct EncodedCapture {
    pub width: u32,
    pub height: u32,
    pub mime: String,
    pub bytes: usize,
    pub data_base64: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WaylandCaptureError {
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
pub(super) struct CacheKey {
    socket_path: PathBuf,
    target: CaptureTarget,
}

impl CacheKey {
    pub(super) fn new(socket_path: &Path, target: &CaptureTarget) -> Self {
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

pub(super) enum SessionFrameOutcome {
    Captured(RawFrame),
    Unchanged {
        title: Option<String>,
        app_id: Option<String>,
    },
}

/// Live `ext-image-copy-capture-v1` session kept open by [`CaptureWorker`] so
/// Fulcrum's own damage tracking can report when a window or display has not
/// changed since this thread's last capture (#538).
pub(super) struct CachedCaptureSession {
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
    pub(super) fn destroy(mut self) {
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
            .globals()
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
pub(super) struct CaptureSessionCache {
    sessions: HashMap<CacheKey, CachedCaptureSession>,
}

impl CaptureSessionCache {
    pub(super) fn take(&mut self, key: &CacheKey) -> Option<CachedCaptureSession> {
        self.sessions.remove(key)
    }

    pub(super) fn remove_and_destroy(&mut self, key: &CacheKey) {
        if let Some(session) = self.sessions.remove(key) {
            session.destroy();
        }
    }

    pub(super) fn insert(&mut self, key: CacheKey, session: CachedCaptureSession) {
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

    pub(super) fn drop_socket(&mut self, socket_path: &Path) {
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

    pub(super) fn clear(&mut self) {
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

pub(super) fn open_capture_session(
    socket_path: &Path,
    target: &CaptureTarget,
    deadline: Instant,
) -> Result<CachedCaptureSession, WaylandCaptureError> {
    let mut raw = RawWayland::connect(socket_path, deadline).map_err(|e| WaylandCaptureError::Failed(e.to_string()))?;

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
            // Bind outputs so the pacing guard tracks slow displays instead of probing inside Fulcrum's refresh window.
            let output_globals: Vec<Global> = raw
                .globals()
                .iter()
                .filter(|g| g.interface == wl_output::NAME)
                .cloned()
                .collect();
            let mut outputs: BTreeMap<u32, (u32, i32)> = BTreeMap::new();
            for g in output_globals {
                let oid = raw.alloc_id();
                let ver = g.version.min(4);
                raw.send(
                    raw.registry_id(),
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
            // Stop (do not destroy) the list and drop other handles so only the target still gets Title/AppId updates.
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
                .globals()
                .iter()
                .filter(|g| g.interface == wl_output::NAME)
                .cloned()
                .collect();
            let mut outputs: BTreeMap<u32, (String, u32, i32)> = BTreeMap::new();
            for g in output_globals {
                let id = raw.alloc_id();
                let ver = g.version.min(4);
                raw.send(
                    raw.registry_id(),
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
        .globals()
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

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[must_use]
pub(super) enum FrameReuse {
    Reusable,
    Destroy,
}

/// Captures one frame on `session`; [`FrameReuse::Destroy`] requires tearing down `session` (preventing `DUPLICATE_FRAME`).
pub(super) fn capture_frame_on_session(
    session: &mut CachedCaptureSession,
    probe_unchanged: bool,
    deadline: Instant,
) -> Result<(SessionFrameOutcome, FrameReuse), WaylandCaptureError> {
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

    // Retry once on `BUFFER_CONSTRAINTS` when the source resizes before capture.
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

        // Trailing `wl_display.sync` detects unchanged frames: Fulcrum renders changes before dispatching `sync` and parks unchanged ones.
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
                // Delayed `Ready` on a discarded probe frame advances `session.damage` for uncaptured pixels; drop session to avoid false `Unchanged`.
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

        let destroy_ok = session
            .raw
            .send(frame_id, ext_image_copy_capture_frame_v1::Request::Destroy, deadline)
            .is_ok()
            & session
                .raw
                .send(buffer_id, wl_buffer::Request::Destroy, deadline)
                .is_ok()
            & session
                .raw
                .send(pool_id, wl_shm_pool::Request::Destroy, deadline)
                .is_ok();
        let mut reuse = if destroy_ok {
            FrameReuse::Reusable
        } else {
            FrameReuse::Destroy
        };

        // Drain the trailing `sync` reply before reusing the session or retrying constraints.
        let keep_session = retry_constraints || matches!(frame_result, Some(Ok(_)));
        if let Some(sid) = sync_id
            && !sync_seen
            && keep_session
            && reuse == FrameReuse::Reusable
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
                                reuse = FrameReuse::Destroy;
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
                                        reuse = FrameReuse::Destroy;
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
                                        session.title = Some(title);
                                    }
                                    ext_foreign_toplevel_handle_v1::Event::AppId { app_id } => {
                                        session.app_id = Some(app_id);
                                    }
                                    ext_foreign_toplevel_handle_v1::Event::Closed => {
                                        reuse = FrameReuse::Destroy;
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
                            reuse = FrameReuse::Destroy;
                            if retry_constraints {
                                return Err(WaylandCaptureError::SessionStopped);
                            }
                            break;
                        }
                    }
                    Ok(None) | Err(_) => {
                        reuse = FrameReuse::Destroy;
                        break;
                    }
                }
            }
            if !sync_seen {
                reuse = FrameReuse::Destroy;
            }
        }

        if let Some(res) = frame_result {
            return res.map(|outcome| (outcome, reuse));
        }
        if retry_constraints && reuse == FrameReuse::Destroy {
            return Err(WaylandCaptureError::SessionStopped);
        }
    }

    Err(WaylandCaptureError::Failed(
        "Capture frame failed after buffer constraint retry".to_string(),
    ))
}

/// Captures one native-resolution frame from `socket_path` using
/// `ext-image-copy-capture-v1`. Runs cleanly on any worker thread.
pub(crate) fn capture_frame_on_socket(
    socket_path: &Path,
    target: &CaptureTarget,
    timeout: Duration,
) -> Result<RawFrame, WaylandCaptureError> {
    let deadline = Instant::now() + timeout;
    let mut session = open_capture_session(socket_path, target, deadline)?;
    let res = capture_frame_on_session(&mut session, false, deadline);
    session.destroy();
    let (outcome, _reuse) = res?;
    match outcome {
        SessionFrameOutcome::Captured(frame) => Ok(frame),
        SessionFrameOutcome::Unchanged { .. } => Err(WaylandCaptureError::Failed(
            "One-shot capture unexpectedly reported unchanged".to_string(),
        )),
    }
}
