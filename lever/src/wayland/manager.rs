//! Fulcrum global Wayland manager and per-thread desktop-context watcher.

use super::tree_messages::{Output, SCALE_ONE, Watch};
use super::wire::{DISPLAY_ID, RawWayland, WireError};
use crate::fulcrum::{DesktopContext, DesktopDisplay, DesktopWindow, WindowRect, sanitize_label};
use fulcrum_wire::{
    ArgReader, ConnectionError, Incoming, NewId,
    protocol::{
        crowbar_agent_v1::{
            crowbar_agent_context_v1, crowbar_agent_manager_v1, crowbar_agent_tree_bridge_v1,
            crowbar_agent_tree_update_v1, crowbar_thread_socket_v1,
        },
        wayland::wl_display,
    },
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, VecDeque},
    os::fd::RawFd,
    path::{Path, PathBuf},
    task::Poll,
    time::{Duration, Instant},
};

/// Desktop-context window lifecycle event emitted by Fulcrum over
/// `crowbar_agent_context_v1`. Carries only desktop-context metadata
/// (`id`, `app_id`, `title`, `workspace`), never window contents.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum WindowEvent {
    Opened(DesktopWindow),
    Closed(DesktopWindow),
}

const MAX_PENDING_WINDOW_EVENTS: usize = 128;
/// How many windows one request names, so that it fits a Wayland message.
const WINDOWS_NAMED_AT_ONCE: usize = 128;

/// Whether a window is in its thread's Agent's workspace and the person is
/// not looking at it.
fn is_unseen(window: &DesktopWindow) -> bool {
    window.in_agent_workspace() && window.display.is_none()
}

#[derive(Default)]
pub(super) struct ContextCache {
    workspace: i32,
    visiting: Option<String>,
    active_window: Option<String>,
    locked: bool,
    pointer_display: Option<String>,
    displays: BTreeMap<String, DesktopDisplay>,
    windows: BTreeMap<String, DesktopWindow>,
    pending_minimized: HashMap<String, bool>,
    received_done: bool,
    batch_opened: Vec<String>,
    batch_closed: Vec<DesktopWindow>,
    /// The threads' windows the person came to see, or no longer sees, since
    /// this was last taken, each with its thread.
    looked_at: BTreeMap<String, String>,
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

    pub(super) fn apply(&mut self, event: crowbar_agent_context_v1::Event) {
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
            crowbar_agent_context_v1::Event::Visiting { thread } => {
                self.visiting = thread.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty());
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
                let minimized = self
                    .pending_minimized
                    .remove(&id)
                    .unwrap_or_else(|| self.windows.get(&id).is_some_and(|w| w.minimized));
                let window = DesktopWindow {
                    id: clean_id,
                    app_id: sanitize_label(&app_id),
                    title: sanitize_label(&title),
                    workspace: workspace as i32,
                    display: display.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty()),
                    mode: Some(mode_str.to_string()),
                    rect: Some(WindowRect { x, y, width, height }),
                    attention: attention != 0,
                    minimized,
                    thread: thread.map(|s| sanitize_label(&s)).filter(|s| !s.is_empty()),
                };
                if let Some(before) = self.windows.get(&id)
                    && is_unseen(before) != is_unseen(&window)
                    && let Some(thread) = &window.thread
                {
                    self.looked_at.insert(window.id.clone(), thread.clone());
                }
                self.windows.insert(id.clone(), window);
                if self.received_done && !existed && !self.batch_opened.contains(&id) {
                    self.batch_opened.push(id);
                }
            }
            crowbar_agent_context_v1::Event::WindowMinimized { id, minimized } => {
                let minimized = minimized != 0;
                if let Some(window) = self.windows.get_mut(&id) {
                    window.minimized = minimized;
                } else {
                    self.pending_minimized.insert(id, minimized);
                }
            }
            crowbar_agent_context_v1::Event::WindowClosed { id } => {
                self.pending_minimized.remove(&id);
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
                self.pending_minimized.clear();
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

    /// Mirrors Fulcrum's `preferred_scale` / `outputs_for_surface` rules in 120ths.
    pub(super) fn window_scale_120(&self, window_id: &str) -> u32 {
        let Some(window) = self.windows.get(window_id) else {
            return SCALE_ONE;
        };
        let named_scale = window
            .display
            .as_deref()
            .and_then(|name| self.displays.get(name))
            .filter(|d| d.scale > 0)
            .map_or(SCALE_ONE, |d| d.scale as u32);
        if window.in_agent_workspace() {
            if window.display.is_some() {
                return named_scale;
            }
            if window.thread.is_none() {
                return SCALE_ONE;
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

    pub(super) fn to_desktop_context(&self) -> DesktopContext {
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
            visiting: self.visiting.clone(),
            active,
            locked: self.locked,
            pointer_display: self.pointer_display.clone(),
            windows,
            displays,
        }
    }
}

struct LiveThreadSocket {
    object_id: u32,
    path: PathBuf,
}

pub(super) fn refresh_tree_watch_scales(
    context: &ContextCache,
    tree_watches: &mut HashMap<String, Watch>,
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

struct OpeningSocket {
    object_id: u32,
    reply: Option<Result<PathBuf, SocketCreateError>>,
}

pub(crate) struct AllowanceCheck {
    serial: u32,
    generation: u64,
    deadline: Instant,
}

struct ManagerConn {
    manager_version: u32,
    serial: u32,
    checks: HashMap<u32, (Instant, Option<bool>)>,
    raw: RawWayland,
    manager_id: u32,
    thread_asks: String,
    context_id: Option<u32>,
    context: ContextCache,
    threads: HashMap<String, LiveThreadSocket>,
    opening: HashMap<String, OpeningSocket>,
    end_turn_deadline: Option<Instant>,
    ephemeral: HashMap<u32, PathBuf>,
    /// The tree bridge's object, when Fulcrum offers it (#530).
    tree_bridge_id: Option<u32>,
    tree_acts: bool,
    /// Watched windows, kept so a display scale change on `context` refreshes
    /// the watch's `scale_120` for the bridge.
    tree_watches: HashMap<String, Watch>,
    /// What Fulcrum told the tree bridge, not yet taken.
    tree_events: VecDeque<TreeBridgeEvent>,
    /// The tree updates sent and not yet answered: the window, and whether the
    /// update was the whole tree.
    tree_updates: HashMap<u32, (String, bool)>,
}

/// What Fulcrum tells Lever's tree bridge (#530).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeBridgeEvent {
    Watch(Watch),
    Unwatch(String),
    Prepare {
        serial: u32,
        window_id: String,
        stamp: u32,
        node: u32,
        action: u32,
    },
    Invoke {
        serial: u32,
    },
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
    socket_deadlines: HashMap<String, Instant>,
    last_connect_attempt: Option<Instant>,
    reconnect_generation: u64,
    last_told: Option<Vec<DesktopWindow>>,
    pub(crate) revoke_reconnect: Duration,
}

#[derive(Clone, Debug)]
enum SocketCreateError {
    /// Connection dropped, EOF, or broken pipe — safe to drop `self.conn` and reconnect once.
    Transport(String),
    /// Protocol-level refusal or timeout; never drop `self.conn`, which owns every thread's socket.
    Refused(String),
}

impl SocketCreateError {
    fn timeout() -> Self {
        Self::Refused("Timed out waiting for Fulcrum to create thread Wayland socket".into())
    }

    fn into_message(self) -> String {
        match self {
            Self::Transport(m) | Self::Refused(m) => m,
        }
    }
}

fn opened_by<'a>(threads: &[String], windows: impl IntoIterator<Item = &'a DesktopWindow>) -> Vec<DesktopWindow> {
    let mut windows: Vec<DesktopWindow> = windows
        .into_iter()
        .filter(|window| window.thread.as_ref().is_some_and(|thread| threads.contains(thread)))
        .cloned()
        .collect();
    windows.sort_by(|a, b| (a.id.len(), &a.id).cmp(&(b.id.len(), &b.id)));
    windows
}

impl FulcrumWaylandManager {
    pub fn new(socket_path: PathBuf) -> Self {
        Self {
            socket_path,
            conn: None,
            socket_deadlines: HashMap::new(),
            last_connect_attempt: None,
            reconnect_generation: 0,
            last_told: None,
            revoke_reconnect: Duration::from_millis(250),
        }
    }

    /// Monotonically increases whenever Lever establishes or drops a manager
    /// connection to Fulcrum (e.g. after Fulcrum restarts), so Lever can mark
    /// running per-thread harnesses stale and respawn them with fresh
    /// `WAYLAND_DISPLAY` sockets.
    pub(crate) fn reconnect_generation(&self) -> u64 {
        self.reconnect_generation
    }

    pub fn raw_fd(&self) -> Option<RawFd> {
        self.conn.as_ref().map(|c| c.raw.raw_fd())
    }

    pub(crate) fn wants_write(&mut self) -> bool {
        self.conn.as_mut().is_some_and(|conn| conn.raw.wants_write())
    }

    pub fn try_connect(&mut self, timeout: Duration) {
        self.last_connect_attempt = Some(Instant::now());
        let deadline = Instant::now() + timeout;
        let _ = self.ensure_connected(deadline);
    }

    pub(crate) fn next_reconnect_wait(&self, min_interval: Duration) -> Option<Duration> {
        if let Some(conn) = self.conn.as_ref() {
            if !conn.raw.is_peer_closed() {
                return conn
                    .end_turn_deadline
                    .map(|deadline| deadline.saturating_duration_since(Instant::now()));
            }
            return Some(Duration::ZERO);
        }
        let interval = if self.socket_deadlines.is_empty() {
            min_interval
        } else {
            min_interval.min(crate::fulcrum::SNAPSHOT_TIMEOUT / 2)
        };
        match self.last_connect_attempt {
            Some(last) => Some(interval.saturating_sub(last.elapsed())),
            None => Some(Duration::ZERO),
        }
    }

    fn drop_connection(&mut self) {
        if let Some(conn) = self.conn.take() {
            if conn.context.received_done {
                self.last_told = Some(conn.context.windows.into_values().collect());
            }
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

    pub(crate) fn reconnect_if_needed(&mut self, timeout: Duration, min_interval: Duration, force: bool) -> bool {
        let just_dropped = self.drop_if_peer_closed();
        if self.conn.is_some() {
            return true;
        }
        if !force
            && !just_dropped
            && self
                .next_reconnect_wait(min_interval)
                .is_some_and(|wait| !wait.is_zero())
        {
            return false;
        }
        self.try_connect(timeout);
        self.conn.is_some()
    }

    fn ensure_connected(&mut self, deadline: Instant) -> Result<&mut ManagerConn, String> {
        self.drop_if_peer_closed();
        if let Some(ref mut conn) = self.conn {
            return Ok(conn);
        }
        let connected = RawWayland::connect_nonblocking(&self.socket_path, deadline);
        if connected.as_ref().is_err_and(WireError::says_no_one_listens) {
            self.last_told = Some(Vec::new());
        } else {
            self.last_told.take_if(|windows| windows.is_empty());
        }
        let mut raw = connected.map_err(|e| format!("Could not connect to Fulcrum Wayland socket: {e}"))?;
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
        let manager_version = raw
            .globals()
            .iter()
            .find(|g| g.interface == crowbar_agent_manager_v1::NAME)
            .map_or(0, |g| g.version);
        let manager_id = raw
            .bind_global(
                crowbar_agent_manager_v1::NAME,
                crowbar_agent_manager_v1::VERSION,
                deadline,
            )
            .map_err(|e| format!("Fulcrum Wayland socket missing manager global: {e}"))?;
        let context_id = match raw.bind_global(
            crowbar_agent_context_v1::NAME,
            crowbar_agent_context_v1::VERSION,
            deadline,
        ) {
            Ok(id) => Some(id),
            Err(WireError::MissingGlobal(_)) => None,
            Err(e) => return Err(format!("Fulcrum Wayland context bind failed: {e}")),
        };
        let tree_acts = raw
            .globals()
            .iter()
            .any(|g| g.interface == crowbar_agent_tree_bridge_v1::NAME && g.version >= 2);
        let tree_bridge_id = match raw.bind_global(
            crowbar_agent_tree_bridge_v1::NAME,
            crowbar_agent_tree_bridge_v1::VERSION,
            deadline,
        ) {
            Ok(id) => Some(id),
            Err(WireError::MissingGlobal(_)) => None,
            Err(e) => return Err(format!("Fulcrum Wayland tree bridge bind failed: {e}")),
        };
        let conn = self.conn.insert(ManagerConn {
            manager_version,
            serial: 0,
            checks: HashMap::new(),
            raw,
            manager_id,
            thread_asks: String::new(),
            context_id,
            context: ContextCache::default(),
            threads: HashMap::new(),
            opening: HashMap::new(),
            end_turn_deadline: None,
            ephemeral: HashMap::new(),
            tree_bridge_id,
            tree_acts,
            tree_watches: HashMap::new(),
            tree_events: VecDeque::new(),
            tree_updates: HashMap::new(),
        });
        self.reconnect_generation = self.reconnect_generation.wrapping_add(1);
        Ok(conn)
    }

    #[cfg(test)]
    pub(crate) fn is_connected(&self) -> bool {
        self.conn.is_some()
    }

    pub(crate) fn asking_threads(&self) -> impl Iterator<Item = &str> {
        self.conn.iter().flat_map(|conn| conn.thread_asks.lines())
    }

    pub(crate) fn waiting_on_person(&self, thread: &str) -> bool {
        self.asking_threads().any(|id| id == thread)
    }

    pub(crate) fn check_allowances(
        &mut self,
        caller: &str,
        target: &str,
        pending_alias: Option<String>,
        timeout: Duration,
    ) -> Option<AllowanceCheck> {
        let conn = self.conn.as_mut().filter(|conn| conn.manager_version >= 3)?;
        let now = Instant::now();
        conn.checks.retain(|_, (deadline, _)| *deadline > now);
        if conn.checks.len() >= 64 {
            return None;
        }
        conn.serial = conn.serial.checked_add(1)?;
        let serial = conn.serial;
        let deadline = now + timeout;
        conn.raw
            .send_now(
                conn.manager_id,
                crowbar_agent_manager_v1::Request::CheckThreadAllowances {
                    serial,
                    caller: caller.into(),
                    target: target.into(),
                    pending_alias,
                },
            )
            .ok()?;
        conn.checks.insert(serial, (deadline, None));
        Some(AllowanceCheck {
            serial,
            generation: self.reconnect_generation,
            deadline,
        })
    }

    pub(crate) fn allowance_wait(&self, check: &AllowanceCheck) -> Duration {
        if self.reconnect_generation == check.generation
            && let Some((_, None)) = self.conn.as_ref().and_then(|conn| conn.checks.get(&check.serial))
        {
            return check.deadline.saturating_duration_since(Instant::now());
        }
        Duration::ZERO
    }

    pub(crate) fn poll_allowances(&mut self, check: &AllowanceCheck) -> Poll<bool> {
        if !self.allowance_wait(check).is_zero() {
            return Poll::Pending;
        }
        Poll::Ready(
            self.reconnect_generation == check.generation
                && self
                    .conn
                    .as_mut()
                    .and_then(|conn| conn.checks.remove(&check.serial))
                    .is_some_and(|(deadline, reply)| deadline > Instant::now() && reply == Some(true)),
        )
    }

    pub(crate) fn cancel_allowances(&mut self, check: AllowanceCheck) {
        if self.reconnect_generation == check.generation
            && let Some(conn) = self.conn.as_mut()
        {
            conn.checks.remove(&check.serial);
        }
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
        if obj == conn.manager_id {
            match crowbar_agent_manager_v1::Event::decode(msg.header.opcode, &mut reader) {
                Ok(crowbar_agent_manager_v1::Event::ThreadAsks { threads }) => conn.thread_asks = threads,
                Ok(crowbar_agent_manager_v1::Event::ThreadAllowances { serial, allowed }) => {
                    if let Some((_, reply)) = conn.checks.get_mut(&serial) {
                        *reply = Some(allowed == 1 && reply.is_none());
                    }
                }
                Err(_) => {}
            }
            return;
        }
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
                    let watch = Watch {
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
                Ok(crowbar_agent_tree_bridge_v1::Event::Prepare {
                    serial,
                    window_id,
                    stamp,
                    node,
                    action,
                }) if conn.tree_acts => {
                    conn.tree_events.push_back(TreeBridgeEvent::Prepare {
                        serial,
                        window_id,
                        stamp,
                        node,
                        action,
                    });
                }
                Ok(crowbar_agent_tree_bridge_v1::Event::Invoke { serial }) if conn.tree_acts => {
                    conn.tree_events.push_back(TreeBridgeEvent::Invoke { serial });
                }
                Ok(crowbar_agent_tree_bridge_v1::Event::Unwatch { window_id }) => {
                    conn.tree_watches.remove(&window_id);
                    conn.tree_events.push_back(TreeBridgeEvent::Unwatch(window_id));
                }
                _ => {}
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
        if let Some(socket) = conn.opening.values_mut().find(|s| s.object_id == obj) {
            socket.reply = Some(Self::socket_reply(msg.header.opcode, &mut reader));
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
        let flushed = conn.raw.flush();
        if !conn.raw.wants_write() {
            conn.end_turn_deadline = None;
        }
        if flushed.is_err()
            || conn
                .end_turn_deadline
                .is_some_and(|deadline| Instant::now() >= deadline)
            || Self::drain_closed_events(conn).is_err()
            || conn.raw.is_peer_closed()
        {
            self.drop_connection();
            self.last_connect_attempt = None;
        }
    }

    /// Returns whether Fulcrum's latest cached desktop context reports the
    /// desktop as locked, if a snapshot has been received.
    pub(crate) fn is_desktop_locked(&self) -> Option<bool> {
        self.conn
            .as_ref()
            .filter(|c| c.context.received_done)
            .map(|c| c.context.locked)
    }

    /// The windows in an Agent's workspace that the person is not looking at.
    pub(crate) fn unseen_windows(&self) -> impl Iterator<Item = &DesktopWindow> {
        self.conn
            .iter()
            .filter(|conn| conn.context.received_done && conn.manager_version >= 4)
            .flat_map(|conn| conn.context.windows.values())
            .filter(|window| is_unseen(window))
    }

    /// The threads' windows the person came to see, or no longer sees, since
    /// this was last asked, each with its thread.
    pub(crate) fn take_looked_at(&mut self) -> BTreeMap<String, String> {
        self.conn
            .as_mut()
            .map_or_default(|conn| std::mem::take(&mut conn.context.looked_at))
    }

    /// The IDs of every open window, once Fulcrum has told them.
    pub(crate) fn open_windows(&self) -> Option<BTreeSet<String>> {
        let conn = self.conn.as_ref().filter(|conn| conn.context.received_done)?;
        Some(conn.context.windows.values().map(|window| window.id.clone()).collect())
    }

    pub(crate) fn windows_of(&self, threads: &[String]) -> Option<Vec<DesktopWindow>> {
        let conn = self.conn.as_ref().filter(|conn| conn.context.received_done)?;
        Some(opened_by(threads, conn.context.windows.values()))
    }

    pub(crate) fn has_no_fulcrum(&self) -> bool {
        self.conn.is_none() && self.last_told.as_ref().is_some_and(Vec::is_empty)
    }

    pub(crate) fn windows_last_told(&self, threads: &[String]) -> Option<Vec<DesktopWindow>> {
        Some(opened_by(threads, self.last_told.as_ref()?))
    }

    /// Asks Fulcrum to ask these of a thread's unseen windows to close.
    pub(crate) fn close_unseen_windows(&mut self, thread_id: &str, windows: &[DesktopWindow]) -> bool {
        self.name_windows(4, windows, |windows| {
            crowbar_agent_manager_v1::Request::CloseUnseenWindows {
                thread_id: thread_id.to_string(),
                windows,
            }
        })
    }

    pub(crate) fn close_windows(&mut self, thread_id: &str, windows: &[DesktopWindow]) -> bool {
        self.name_windows(5, windows, |windows| crowbar_agent_manager_v1::Request::CloseWindows {
            thread_id: thread_id.to_string(),
            windows,
        })
    }

    fn name_windows(
        &mut self,
        since: u32,
        windows: &[DesktopWindow],
        request: impl Fn(String) -> crowbar_agent_manager_v1::Request,
    ) -> bool {
        self.drop_if_peer_closed();
        let Some(conn) = self.conn.as_mut().filter(|conn| conn.manager_version >= since) else {
            return false;
        };
        for named in windows.chunks(WINDOWS_NAMED_AT_ONCE) {
            let request = request(named.iter().map(|w| w.id.as_str()).collect::<Vec<_>>().join("\n"));
            if conn.raw.send_now(conn.manager_id, request).is_err() {
                self.drop_connection();
                return false;
            }
        }
        true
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
    pub(crate) fn end_turn(&mut self, thread_id: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        self.drop_if_peer_closed();
        let Some(conn) = self.conn.as_mut() else {
            return true;
        };
        let request = crowbar_agent_manager_v1::Request::EndTurn {
            thread_id: thread_id.to_string(),
        };
        let sent = if conn.threads.contains_key(thread_id) {
            conn.raw.send(conn.manager_id, request, deadline)
        } else {
            conn.raw.send_now(conn.manager_id, request)
        };
        if sent.is_err() {
            self.drop_connection();
            return false;
        }
        if conn.raw.wants_write() {
            conn.end_turn_deadline.get_or_insert(deadline);
        } else {
            conn.end_turn_deadline = None;
        }
        true
    }

    /// Revokes all Fulcrum shares for `thread_id`. Fail-closed: if Fulcrum does
    /// not confirm within `timeout`, drops the persistent manager connection so
    /// Fulcrum clears every Allowance immediately, then attempts a clean reconnect.
    pub(crate) fn revoke_thread_shares(&mut self, thread_id: &str, timeout: Duration) -> bool {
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
            self.try_connect(self.revoke_reconnect);
        }
        ok
    }

    fn request_socket(conn: &mut ManagerConn, thread_id: &str) -> Result<u32, SocketCreateError> {
        let obj_id = conn.raw.alloc_id();
        conn.raw
            .send_now(
                conn.manager_id,
                crowbar_agent_manager_v1::Request::CreateThreadSocket {
                    id: NewId(obj_id),
                    thread_id: thread_id.to_string(),
                },
            )
            .map_err(|e| SocketCreateError::Transport(format!("Failed to request thread Wayland socket: {e}")))?;
        Ok(obj_id)
    }

    fn socket_reply(opcode: u16, reader: &mut ArgReader<'_>) -> Result<PathBuf, SocketCreateError> {
        match crowbar_thread_socket_v1::Event::decode(opcode, reader) {
            Ok(crowbar_thread_socket_v1::Event::Ready { path }) => Ok(PathBuf::from(path)),
            Ok(crowbar_thread_socket_v1::Event::Failed { reason }) => Err(SocketCreateError::Refused(format!(
                "Fulcrum refused to create thread Wayland socket: {reason}"
            ))),
            Ok(crowbar_thread_socket_v1::Event::Closed) => Err(SocketCreateError::Refused(
                "Fulcrum closed the thread Wayland socket before ready".to_string(),
            )),
            Err(e) => Err(SocketCreateError::Transport(format!(
                "Malformed thread socket reply from Fulcrum: {e}"
            ))),
        }
    }

    fn flush_socket_request(conn: &mut ManagerConn, deadline: Instant) -> Result<(), SocketCreateError> {
        conn.raw.flush_until(deadline).map_err(|e| match e {
            WireError::Timeout(_) => SocketCreateError::timeout(),
            _ => SocketCreateError::Transport(format!("Failed to request thread Wayland socket: {e}")),
        })
    }

    fn next_socket_event(conn: &mut ManagerConn, deadline: Instant) -> Result<Incoming, SocketCreateError> {
        conn.raw
            .next_event(deadline)
            .map_err(|e| SocketCreateError::Transport(format!("Failed waiting for thread Wayland socket: {e}")))?
            .ok_or_else(SocketCreateError::timeout)
    }

    fn create_socket_inner(
        conn: &mut ManagerConn,
        thread_id: &str,
        deadline: Instant,
    ) -> Result<(u32, PathBuf), SocketCreateError> {
        let obj_id = Self::request_socket(conn, thread_id)?;
        let result = Self::wait_for_socket(conn, obj_id, deadline);
        if result.is_err() {
            Self::destroy_dead_socket_object(conn, obj_id);
        }
        result.map(|path| (obj_id, path))
    }

    fn wait_for_socket(conn: &mut ManagerConn, obj_id: u32, deadline: Instant) -> Result<PathBuf, SocketCreateError> {
        Self::flush_socket_request(conn, deadline)?;
        loop {
            let msg = Self::next_socket_event(conn, deadline)?;
            if msg.header.object == obj_id {
                let mut reader = ArgReader::new(&msg.body, conn.raw.fds());
                return Self::socket_reply(msg.header.opcode, &mut reader);
            }
            Self::handle_manager_event(conn, msg);
        }
    }

    pub(crate) fn socket_wait(&self, thread_id: &str) -> Duration {
        if let Some(conn) = &self.conn
            && conn.opening.get(thread_id).is_none_or(|socket| socket.reply.is_some())
        {
            return Duration::ZERO;
        }
        self.socket_deadlines
            .get(thread_id)
            .map_or_default(|deadline| deadline.saturating_duration_since(Instant::now()))
    }

    fn discard_opening_socket(&mut self, object: u32) {
        if let Some(conn) = self.conn.as_mut()
            && conn
                .raw
                .send_now(object, crowbar_thread_socket_v1::Request::Destroy)
                .is_err()
        {
            self.drop_connection();
        }
    }

    pub(crate) fn cancel_socket_request(&mut self, thread_id: &str) {
        self.socket_deadlines.remove(thread_id);
        if let Some(conn) = self.conn.as_mut()
            && let Some(socket) = conn.opening.remove(thread_id)
        {
            self.discard_opening_socket(socket.object_id);
        }
    }

    pub(crate) fn poll_thread_socket(&mut self, thread_id: &str, timeout: Duration) -> Poll<Result<PathBuf, String>> {
        self.drain_events();
        if !self.socket_wait(thread_id).is_zero() {
            return Poll::Pending;
        }
        let now = Instant::now();
        let deadline = self.socket_deadlines.remove(thread_id).unwrap_or(now + timeout);
        let Some(conn) = self.conn.as_mut() else {
            if now >= deadline {
                return Poll::Ready(Err(SocketCreateError::timeout().into_message()));
            }
            self.socket_deadlines.insert(thread_id.to_string(), deadline);
            return Poll::Pending;
        };
        if let Some(socket) = conn.opening.remove(thread_id) {
            let reply = socket.reply.unwrap_or_else(|| Err(SocketCreateError::timeout()));
            let path = match reply {
                Ok(path) => path,
                Err(err) => {
                    self.discard_opening_socket(socket.object_id);
                    return Poll::Ready(Err(err.into_message()));
                }
            };
            conn.threads.insert(
                thread_id.to_string(),
                LiveThreadSocket {
                    object_id: socket.object_id,
                    path: path.clone(),
                },
            );
            return Poll::Ready(Ok(path));
        }
        if let Some(path) = Self::live_socket(conn, thread_id) {
            return Poll::Ready(Ok(path));
        }
        if now >= deadline {
            return Poll::Ready(Err(SocketCreateError::timeout().into_message()));
        }
        match Self::request_socket(conn, thread_id) {
            Ok(object_id) => {
                self.socket_deadlines.insert(thread_id.to_string(), deadline);
                conn.opening
                    .insert(thread_id.to_string(), OpeningSocket { object_id, reply: None });
                Poll::Pending
            }
            Err(err) => {
                self.drop_connection();
                Poll::Ready(Err(err.into_message()))
            }
        }
    }

    fn live_socket(conn: &mut ManagerConn, thread_id: &str) -> Option<PathBuf> {
        let existing = conn.threads.get(thread_id)?;
        if existing.path.exists() {
            return Some(existing.path.clone());
        }
        conn.threads.remove(thread_id);
        None
    }

    /// Returns the Wayland socket path for `thread_id`, creating it on Fulcrum
    /// if this thread does not yet hold one.
    pub fn ensure_thread_socket(&mut self, thread_id: &str, timeout: Duration) -> Result<PathBuf, String> {
        let deadline = Instant::now() + timeout;
        let deadline = self
            .socket_deadlines
            .get(thread_id)
            .copied()
            .map_or(deadline, |end| end.min(deadline));
        let had_conn = self.conn.is_some();
        let result = match self.ensure_thread_socket_once(thread_id, deadline) {
            Ok(path) => Ok(path),
            Err(SocketCreateError::Transport(err)) if had_conn && Instant::now() < deadline => {
                // Only reconnect on transport loss; dropping `self.conn` on refusal/timeout closes every thread's socket.
                self.drop_connection();
                self.ensure_thread_socket_once(thread_id, deadline).map_err(|_| err)
            }
            Err(err) => Err(err.into_message()),
        };
        if result.is_ok() {
            self.socket_deadlines.remove(thread_id);
        }
        result
    }

    fn ensure_thread_socket_once(&mut self, thread_id: &str, deadline: Instant) -> Result<PathBuf, SocketCreateError> {
        let conn = self.ensure_connected(deadline).map_err(SocketCreateError::Transport)?;
        if let Err(e) = Self::drain_closed_events(conn) {
            return Err(SocketCreateError::Transport(format!(
                "Fulcrum Wayland manager connection closed: {e}"
            )));
        }
        if let Some(path) = Self::live_socket(conn, thread_id) {
            return Ok(path);
        }
        let (obj_id, path) = if let Some(socket) = conn.opening.get(thread_id) {
            if socket.reply.is_none() {
                Self::flush_socket_request(conn, deadline)?;
            }
            loop {
                let socket = &conn.opening[thread_id];
                if let Some(reply) = &socket.reply {
                    let ready = (socket.object_id, reply.clone()?);
                    conn.opening.remove(thread_id);
                    break ready;
                }
                let msg = Self::next_socket_event(conn, deadline)?;
                Self::handle_manager_event(conn, msg);
            }
        } else {
            Self::create_socket_inner(conn, thread_id, deadline)?
        };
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
    pub(crate) fn thread_socket_path(&self, thread_id: &str) -> Option<PathBuf> {
        self.conn.as_ref()?.threads.get(thread_id).map(|sock| sock.path.clone())
    }

    /// Destroys the thread's Wayland socket on Fulcrum (called when a thread is
    /// archived, deleted, or its harness is torn down), returning the removed
    /// socket path so [`CaptureWorker`] can drop any cached capture sessions.
    pub(crate) fn destroy_thread_socket(&mut self, thread_id: &str) -> Option<PathBuf> {
        self.cancel_socket_request(thread_id);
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
    pub(crate) fn create_ephemeral_socket(&mut self, key: &str, timeout: Duration) -> Result<(u32, PathBuf), String> {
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

    pub(crate) fn destroy_ephemeral_socket(&mut self, object_id: u32) {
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

    pub(crate) fn shutdown(&mut self) {
        self.socket_deadlines.clear();
        self.conn = None;
    }

    /// What Fulcrum has told the tree bridge since this was last asked.
    pub fn take_tree_events(&mut self) -> Vec<TreeBridgeEvent> {
        self.conn.as_mut().map_or_default(|c| c.tree_events.drain(..).collect())
    }

    /// Gives Fulcrum what the bridge has: a window's tree, or a change to it,
    /// or that none can be read.
    pub fn send_tree_output(&mut self, output: &Output, timeout: Duration) -> Result<(), String> {
        let Some(conn) = self.conn.as_mut() else {
            return Err("Lever has no connection to Fulcrum".into());
        };
        let Some(bridge) = conn.tree_bridge_id else {
            return Err("Fulcrum offers no tree bridge".into());
        };
        let deadline = Instant::now() + timeout;
        let sent = match output {
            Output::Ready { serial } => conn.raw.send(
                bridge,
                crowbar_agent_tree_bridge_v1::Request::Ready { serial: *serial },
                deadline,
            ),
            Output::Finished { serial, accepted } => conn.raw.send(
                bridge,
                crowbar_agent_tree_bridge_v1::Request::Finished {
                    serial: *serial,
                    accepted: *accepted,
                },
                deadline,
            ),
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
                stamp,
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
                    // Track only updates Fulcrum received or may have queued.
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
                    if conn.tree_acts {
                        conn.raw.send(
                            id,
                            crowbar_agent_tree_update_v1::Request::Offer { stamp: *stamp },
                            deadline,
                        )?;
                    }
                    conn.raw.send(
                        id,
                        crowbar_agent_tree_update_v1::Request::Commit { focus: *focus },
                        deadline,
                    )
                })();
                // Withdraw partial updates so Fulcrum does not hold the object open.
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
pub(crate) struct ThreadContextWatcher {
    raw: RawWayland,
    context_id: u32,
    context: ContextCache,
}

impl ThreadContextWatcher {
    /// Connects to a thread's Wayland socket, binds `crowbar_agent_context_v1`,
    /// and waits for the initial desktop context snapshot (`done`) within
    /// `timeout`.
    pub(crate) fn connect(socket_path: &Path, timeout: Duration) -> Result<Self, String> {
        let deadline = Instant::now() + timeout;
        // Non-blocking connect bounds accept-queue waits by `timeout` so a wedged Fulcrum cannot stall Lever.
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
            .bind_global(
                crowbar_agent_context_v1::NAME,
                crowbar_agent_context_v1::VERSION,
                deadline,
            )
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
        // Keep queued post-snapshot events for `drain_events()`; `ContextCache` drops events before initial `Done`.
        Ok(Self {
            raw,
            context_id,
            context,
        })
    }

    pub(crate) fn raw_fd(&self) -> RawFd {
        self.raw.raw_fd()
    }

    /// Non-blockingly drains queued desktop context events on this thread's
    /// Wayland socket and returns any window open/close transitions.
    pub(crate) fn drain_events(&mut self) -> Result<Vec<WindowEvent>, String> {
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
