//! The tree of a window's controls (ADR 0047, #530).
//!
//! Fulcrum keeps a tree for each window the Agent may see and some thread
//! has asked to read, tied to the window's surface and bounded in size: each
//! control's role, name, text, states, the acts it takes, and its place in
//! the window's own logical coordinates. The vocabulary is AccessKit's.
//!
//! - `crowbar_agent_tree_bridge_v1`, on Lever's own connection alone: Fulcrum
//!   says which windows it wants a tree for (`watch`, with the process that
//!   owns the window, its title, and its geometry) and when it no longer
//!   does (`unwatch`). Lever's bridge reads each from the accessibility bus
//!   and gives it with `crowbar_agent_tree_update_v1`, and then each change.
//! - `crowbar_agent_ops_v1.read_tree`, on a thread's socket: a reader is
//!   given the tree, and then each change, under any share that lets its
//!   thread see the window: a capture share, a use share, or YOLO mode. It
//!   is refused, with the reason, otherwise, and always while the desktop is
//!   locked.
//!
//! A window is watched from the first read of it, only while some thread
//! may see it, and never while the desktop is locked. When none may, or the
//! window closes, or no thread has read it for a while, Fulcrum drops the
//! tree and tells the bridge.
//!
//! A read's first tree is a take, as a capture is: it uses up a one-shot
//! share, draws the brief outline, and is told as `share_take`. A read that
//! only a one-shot share allowed ends after that first tree.

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet, VecDeque},
    hash::{Hash, Hasher},
    time::{Duration, Instant},
};

use fulcrum_wire::protocol::{
    crowbar_agent_v1::{crowbar_agent_tree_bridge_v1, crowbar_agent_tree_update_v1, crowbar_agent_tree_v1},
    wayland::wl_display,
};

use crate::{
    State,
    client::{ClientId, ObjectKind, ProtocolError},
    control::{parse_window_id, window_id},
    event_loop::{TimerId, TimerKey},
    limits::{
        CLIENT_TREE_READS, CLIENT_TREE_UPDATES, TREE_BYTES, TREE_NAME_BYTES, TREE_NODES, TREE_ROLE_BYTES,
        TREE_VALUE_BYTES,
    },
    log,
    shares::{CaptureOutlineTarget, ShareTarget},
    surface::SurfaceId,
};

pub(crate) const TREE_BRIDGE_VERSION: u32 = 1;
/// How long a reader waits for the bridge's first tree of a window before it
/// is told none came.
pub const TREE_WAIT: Duration = Duration::from_secs(5);
/// How long a window no thread is reading stays watched: long enough that an
/// Agent reading a window again soon finds its tree held.
pub const TREE_IDLE: Duration = Duration::from_secs(30);
/// What each node costs against [`TREE_BYTES`], besides its text.
const NODE_OVERHEAD: usize = 64;
/// The most `node` and `remove` requests one update may stage.
const STAGED_OPS: usize = 2 * TREE_NODES;
/// A reader whose client already has this much waiting is not sent a tree
/// or a change: it is refused as busy, and may read again.
const READER_BACKPRESSURE: usize = 768 * 1024;
const MAX_MESSAGE_BYTES: usize = 256;

/// One control in a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Node {
    pub parent: u32,
    pub index: u32,
    pub role: String,
    pub name: String,
    pub value: String,
    pub states: u32,
    pub actions: u32,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Node {
    fn bytes(&self) -> usize {
        NODE_OVERHEAD + self.role.len() + self.name.len() + self.value.len()
    }

    fn event(&self, id: u32) -> crowbar_agent_tree_v1::Event {
        crowbar_agent_tree_v1::Event::Node {
            id,
            parent: self.parent,
            index: self.index,
            role: self.role.clone(),
            name: self.name.clone(),
            value: self.value.clone(),
            states: self.states,
            actions: self.actions,
            x: self.x,
            y: self.y,
            width: self.width,
            height: self.height,
        }
    }
}

/// Whether a role is a plausible AccessKit role name: short, lower-case
/// ASCII, digits, and underscores.
fn valid_role(role: &str) -> bool {
    !role.is_empty()
        && role.len() <= TREE_ROLE_BYTES
        && role
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
}

/// What the bridge was last told of a watched window.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Watch {
    pid: u32,
    title: String,
    /// How many of the process's windows have the title, this one included.
    alike: u32,
    geometry: (i32, i32, i32, i32),
    surface: (i32, i32),
}

#[derive(Debug)]
enum TreeState {
    /// Asked for, and not yet given: readers wait, until the timer.
    Waiting(TimerId),
    Ready,
    /// The bridge said it can give no tree for the window, or gave none in
    /// time.
    Unavailable(String),
}

/// A watched window's tree.
#[derive(Debug)]
pub(crate) struct WindowTree {
    nodes: HashMap<u32, Node>,
    focus: u32,
    bytes: usize,
    state: TreeState,
    told: Watch,
    /// Set while no thread reads the window: it is dropped when it runs out.
    idle: Option<TimerId>,
}

impl WindowTree {
    /// The root, then every node under it, breadth first, in each parent's
    /// order.
    fn in_order(&self) -> Vec<u32> {
        let mut children: HashMap<u32, Vec<(u32, u32)>> = HashMap::new();
        let mut root = None;
        for (&id, node) in &self.nodes {
            if node.parent == 0 {
                root = Some(id);
            } else {
                children.entry(node.parent).or_default().push((node.index, id));
            }
        }
        let mut order = Vec::with_capacity(self.nodes.len());
        let mut queue: VecDeque<u32> = root.into_iter().collect();
        while let Some(id) = queue.pop_front() {
            order.push(id);
            if let Some(mut kids) = children.remove(&id) {
                kids.sort_unstable();
                queue.extend(kids.into_iter().map(|(_, kid)| kid));
            }
        }
        order
    }
}

/// One live read on a thread's socket.
#[derive(Debug)]
struct Reader {
    thread: String,
    surface: SurfaceId,
    /// Whether the whole tree has been sent; changes follow it.
    started: bool,
}

/// One change the bridge is making, not yet committed.
#[derive(Debug, Default)]
struct Staged {
    surface: Option<SurfaceId>,
    nodes: Vec<(u32, Node)>,
    removes: Vec<u32>,
    /// Whether the change is the whole tree.
    replace: bool,
    /// Whether it was dropped for a newer change to its window, or because
    /// its window is no longer watched: it holds nothing, counts against no
    /// bound, and its commit is refused.
    dropped: bool,
    /// Why the change will be refused at commit, once something is wrong.
    fault: Option<(u32, String)>,
}

impl Staged {
    /// Lets go of what the change holds; its commit is refused with `why`.
    fn drop_for(&mut self, why: &str) {
        self.nodes = Vec::new();
        self.removes = Vec::new();
        self.dropped = true;
        self.fault = Some((crowbar_agent_tree_update_v1::reason::NOT_WATCHED, why.into()));
    }
}

#[derive(Default)]
pub(crate) struct Trees {
    windows: HashMap<SurfaceId, WindowTree>,
    readers: HashMap<(ClientId, u32), Reader>,
    staged: HashMap<(ClientId, u32), Staged>,
    bridge: Option<(ClientId, u32)>,
    last_fingerprint: Option<u64>,
    /// How long a read waits for the bridge, and a window no one reads stays
    /// watched: [`TREE_WAIT`] and [`TREE_IDLE`], unless a test sets them.
    timeouts: Option<(Duration, Duration)>,
}

impl Trees {
    fn wait(&self) -> Duration {
        self.timeouts.map_or(TREE_WAIT, |t| t.0)
    }

    fn idle(&self) -> Duration {
        self.timeouts.map_or(TREE_IDLE, |t| t.1)
    }
}

fn cap(text: &str, max: usize) -> String {
    let mut end = text.len().min(max);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// A tree read's refusal reason, by its name.
fn read_reason(code: &str) -> u32 {
    use crowbar_agent_tree_v1::reason;
    match code {
        "not_shared" => reason::NOT_SHARED,
        "locked" => reason::LOCKED,
        "not_found" => reason::NOT_FOUND,
        "unavailable" => reason::UNAVAILABLE,
        "busy" => reason::BUSY,
        _ => reason::INVALID_REQUEST,
    }
}

impl State {
    /// Sets how long a read waits for the bridge and how long a window no
    /// one reads stays watched, for tests.
    pub fn set_tree_timeouts_for_test(&mut self, wait: Duration, idle: Duration) {
        self.trees.timeouts = Some((wait, idle));
    }

    /// Whether Fulcrum holds a tree, or waits for one, for this window.
    pub fn tree_is_watched(&self, window: &str) -> bool {
        parse_window_id(window).is_some_and(|s| self.trees.windows.contains_key(&s))
    }

    /// Whether a bridge is bound now. A second is refused while one is.
    pub(crate) fn prepare_tree_bridge(&self, registry: u32) -> Result<(), ProtocolError> {
        if self.trees.bridge.is_some() {
            return Err(ProtocolError {
                object: registry,
                code: wl_display::error::NO_MEMORY,
                message: "a crowbar_agent_tree_bridge_v1 is already bound".into(),
            });
        }
        Ok(())
    }

    /// Called when Lever binds `crowbar_agent_tree_bridge_v1`.
    pub(crate) fn tree_bridge_bound(&mut self, client_id: ClientId, object_id: u32) {
        self.trees.bridge = Some((client_id, object_id));
        log::debug!("trees: Lever's bridge is bound");
    }

    /// Why `thread` may not read `surface`'s tree now, or Ok.
    fn tree_read_gate(&self, thread: &str, surface: SurfaceId) -> Result<(), (&'static str, &'static str)> {
        // A window the thread opened is its own: it needs no share, and is
        // read while the desktop is locked too, as it is captured.
        if self.thread_owns_window(thread, surface) {
            return Ok(());
        }
        if self.locked() {
            return Err(("locked", "the desktop is locked"));
        }
        let exists = self
            .windows
            .iter()
            .any(|w| w.surface == surface && !self.is_agent_window(w.surface));
        if !exists {
            return Err(("not_found", "no such window"));
        }
        if !self.thread_can_see_window(thread, surface) {
            return Err(("not_shared", "no share lets this thread see the window"));
        }
        Ok(())
    }

    /// Why a reader that has its tree may not be sent a change to it now, or
    /// Ok: it needs a share a take does not use up, as a one-time share left
    /// behind by one it no longer holds is not.
    fn tree_change_gate(&self, thread: &str, surface: SurfaceId) -> Result<(), (&'static str, &'static str)> {
        self.tree_read_gate(thread, surface)?;
        if self.thread_owns_window(thread, surface) {
            return Ok(());
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        if !self
            .shares
            .has_standing_window_share(thread, surface, disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)))
        {
            return Err(("not_shared", "no share that lasts lets this thread see the window"));
        }
        Ok(())
    }

    /// Whether any thread with a socket may see `surface` now.
    fn some_thread_can_see(&self, surface: SurfaceId) -> bool {
        let threads: HashSet<&str> = self
            .thread_sockets
            .sockets
            .values()
            .map(|s| s.thread_id.as_str())
            .collect();
        threads.into_iter().any(|t| self.thread_can_see_window(t, surface))
    }

    /// What the bridge is told of a window: its process, title, and geometry.
    fn watch_of(&self, surface: SurfaceId) -> Watch {
        let geometry = self.window_geometry(surface);
        let surface_size = self.surfaces.get(&surface).map_or((0, 0), |s| s.current.size());
        let pid = self
            .xdg
            .get(&surface)
            .and_then(|_| self.surfaces.get(&surface))
            .and_then(|s| self.clients.get(&s.client))
            .and_then(|c| c.pid)
            .unwrap_or(0);
        let title = self
            .xdg
            .get(&surface)
            .map(|xdg| cap(&xdg.toplevel.title, TREE_NAME_BYTES))
            .unwrap_or_default();
        let alike = if pid == 0 {
            1
        } else {
            self.windows
                .iter()
                .filter(|w| !self.is_agent_window(w.surface))
                .filter(|w| {
                    self.surfaces
                        .get(&w.surface)
                        .and_then(|s| self.clients.get(&s.client))
                        .and_then(|c| c.pid)
                        == Some(pid)
                })
                .filter(|w| {
                    self.xdg
                        .get(&w.surface)
                        .is_some_and(|x| cap(&x.toplevel.title, TREE_NAME_BYTES) == title)
                })
                .count()
                .max(1) as u32
        };
        Watch {
            pid,
            title,
            alike,
            geometry: (geometry.x, geometry.y, geometry.width, geometry.height),
            surface: surface_size,
        }
    }

    fn send_watch(&mut self, surface: SurfaceId, watch: &Watch) {
        let Some((client_id, object)) = self.trees.bridge else {
            return;
        };
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.send(
                object,
                crowbar_agent_tree_bridge_v1::Event::Watch {
                    window_id: window_id(surface),
                    pid: watch.pid,
                    title: watch.title.clone(),
                    alike: watch.alike,
                    x: watch.geometry.0,
                    y: watch.geometry.1,
                    width: watch.geometry.2,
                    height: watch.geometry.3,
                    surface_width: watch.surface.0,
                    surface_height: watch.surface.1,
                },
            );
        }
    }

    /// Starts watching `surface`, when it is not watched yet.
    fn watch_tree(&mut self, surface: SurfaceId) {
        if self.trees.windows.contains_key(&surface) {
            return;
        }
        let told = self.watch_of(surface);
        let timer = self
            .event_loop
            .set_timer(Instant::now() + self.trees.wait(), TimerKey::TreeWait(surface));
        self.trees.windows.insert(
            surface,
            WindowTree {
                nodes: HashMap::new(),
                focus: 0,
                bytes: 0,
                state: TreeState::Waiting(timer),
                told: told.clone(),
                idle: None,
            },
        );
        log::debug!("trees: watching window {} of process {}", window_id(surface), told.pid);
        self.send_watch(surface, &told);
    }

    /// Stops watching `surface`, drops its tree, and tells the bridge.
    fn unwatch_tree(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.windows.remove(&surface) else {
            return;
        };
        if let TreeState::Waiting(timer) = tree.state {
            self.event_loop.cancel_timer(timer);
        }
        if let Some(timer) = tree.idle {
            self.event_loop.cancel_timer(timer);
        }
        for staged in self.trees.staged.values_mut() {
            if staged.surface == Some(surface) && !staged.dropped {
                staged.drop_for("Fulcrum is not watching that window");
            }
        }
        log::debug!("trees: dropped the tree of window {}", window_id(surface));
        if let Some((client_id, object)) = self.trees.bridge
            && let Some(client) = self.clients.get_mut(&client_id)
        {
            client.send(
                object,
                crowbar_agent_tree_bridge_v1::Event::Unwatch {
                    window_id: window_id(surface),
                },
            );
        }
    }

    /// Refuses one reader, once, and forgets it.
    fn refuse_reader(&mut self, key: (ClientId, u32), code: &str, message: &str) {
        self.forget_reader(key);
        if let Some(client) = self.clients.get_mut(&key.0)
            && client.objects.contains_key(&key.1)
        {
            client.send(
                key.1,
                crowbar_agent_tree_v1::Event::Refused {
                    reason: read_reason(code),
                    message: cap(message, MAX_MESSAGE_BYTES),
                },
            );
        }
    }

    fn refuse_readers_of(&mut self, surface: SurfaceId, code: &str, message: &str) {
        let keys: Vec<_> = self
            .trees
            .readers
            .iter()
            .filter(|(_, r)| r.surface == surface)
            .map(|(k, _)| *k)
            .collect();
        for key in keys {
            self.refuse_reader(key, code, message);
        }
    }

    /// Forgets one reader. When it was its window's last, the window stays
    /// watched for [`TREE_IDLE`], and is then dropped.
    fn forget_reader(&mut self, key: (ClientId, u32)) {
        let Some(reader) = self.trees.readers.remove(&key) else {
            return;
        };
        let surface = reader.surface;
        if self.trees.readers.values().any(|r| r.surface == surface) {
            return;
        }
        let deadline = Instant::now() + self.trees.idle();
        let Some(tree) = self.trees.windows.get_mut(&surface) else {
            return;
        };
        if let Some(old) = tree.idle.take() {
            self.event_loop.cancel_timer(old);
        }
        tree.idle = Some(self.event_loop.set_timer(deadline, TimerKey::TreeIdle(surface)));
    }

    /// No thread has read the window for a while: drop its tree.
    pub(crate) fn tree_idle_timer(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.windows.get(&surface) else {
            return;
        };
        match tree.idle {
            Some(timer) if !self.event_loop.timer_is_set(timer) => {}
            _ => return,
        }
        if !self.trees.readers.values().any(|r| r.surface == surface) {
            self.unwatch_tree(surface);
        }
    }

    /// Whether `client` has room for about `bytes` more.
    fn reader_has_room(&self, client_id: ClientId, bytes: usize) -> bool {
        self.clients
            .get(&client_id)
            .is_some_and(|c| !c.doomed && c.conn.waiting() + bytes <= READER_BACKPRESSURE)
    }

    /// Sends a reader the whole tree, followed by done. The first a read is
    /// sent is a take: it uses up a one-shot share, draws the brief outline,
    /// and is told as `share_take`; a read only a one-shot share allowed then
    /// ends.
    fn send_whole_tree(&mut self, key: (ClientId, u32), surface: SurfaceId) {
        let Some((thread, started)) = self.trees.readers.get(&key).map(|r| (r.thread.clone(), r.started)) else {
            return;
        };
        if let Err((code, message)) = self.tree_read_gate(&thread, surface) {
            self.refuse_reader(key, code, message);
            return;
        }
        let Some(tree) = self.trees.windows.get(&surface) else {
            return;
        };
        if !self.reader_has_room(key.0, tree.bytes) {
            self.refuse_reader(key, "busy", "the reader has too much waiting; read again");
            return;
        }
        let events: Vec<_> = tree
            .in_order()
            .into_iter()
            .filter_map(|id| tree.nodes.get(&id).map(|n| n.event(id)))
            .collect();
        let focus = tree.focus;
        if let Some(client) = self.clients.get_mut(&key.0) {
            for event in events {
                client.send(key.1, event);
            }
            client.send(key.1, crowbar_agent_tree_v1::Event::Done { focus });
        }
        if let Some(reader) = self.trees.readers.get_mut(&key) {
            reader.started = true;
        }
        if started {
            return;
        }
        // A thread's own window takes no share, so nothing is spent and no
        // take of the person's is told; locked, nothing shows.
        if self.thread_owns_window(&thread, surface) {
            if !self.locked() {
                self.show_capture_outline(CaptureOutlineTarget::Window(surface));
            }
            return;
        }
        let disp_ws = self.window_display_and_workspace_for_use(surface);
        self.shares.consume_capture_once_wayland(
            &thread,
            &ShareTarget::Window(surface),
            disp_ws.as_ref().map(|(d, ws)| (d.as_str(), *ws)),
            self.workspace,
        );
        self.show_capture_outline(CaptureOutlineTarget::Window(surface));
        self.emit_share_take(&thread, "window", Some(&window_id(surface)));
        if !self.thread_can_see_window(&thread, surface) {
            self.refuse_reader(key, "not_shared", "the one-time share was used by this read");
        }
    }

    /// Handles `crowbar_agent_ops_v1.read_tree` from a thread's socket.
    pub(crate) fn read_tree(
        &mut self,
        client_id: ClientId,
        id: fulcrum_wire::NewId,
        version: u32,
        thread: Option<String>,
        window: &str,
    ) -> Result<(), ProtocolError> {
        let held = self.trees.readers.keys().filter(|(c, _)| *c == client_id).count();
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_agent_tree_v1::NAME),
                Some(&crowbar_agent_tree_v1::INFO),
                version,
                ObjectKind::AgentTree,
            )?;
        }
        let key = (client_id, id.0);
        let Some(thread) = thread else {
            self.refuse_reader(key, "invalid_request", "a tree is read on a thread's socket");
            return Ok(());
        };
        if held >= CLIENT_TREE_READS {
            self.refuse_reader(key, "busy", "too many live tree reads");
            return Ok(());
        }
        let Some(surface) = parse_window_id(window.trim()) else {
            self.refuse_reader(key, "invalid_request", "window_id must be a window ID like 0x5");
            return Ok(());
        };
        if let Err((code, message)) = self.tree_read_gate(&thread, surface) {
            self.refuse_reader(key, code, message);
            return Ok(());
        }
        if self.trees.bridge.is_none() {
            self.refuse_reader(
                key,
                "unavailable",
                "Lever's bridge to the accessibility bus is not running",
            );
            return Ok(());
        }
        self.trees.readers.insert(
            key,
            Reader {
                thread,
                surface,
                started: false,
            },
        );
        self.watch_tree(surface);
        if let Some(timer) = self.trees.windows.get_mut(&surface).and_then(|t| t.idle.take()) {
            self.event_loop.cancel_timer(timer);
        }
        match &self.trees.windows[&surface].state {
            TreeState::Ready => self.send_whole_tree(key, surface),
            TreeState::Unavailable(message) => {
                let message = message.clone();
                self.refuse_reader(key, "unavailable", &message);
            }
            TreeState::Waiting(_) => {}
        }
        Ok(())
    }

    /// Handles requests on `crowbar_agent_tree_v1`.
    pub(crate) fn agent_tree_request(&mut self, client_id: ClientId, object_id: u32) {
        self.forget_reader((client_id, object_id));
    }

    /// The bridge gave no tree in time.
    pub(crate) fn tree_wait_timer(&mut self, surface: SurfaceId) {
        let Some(tree) = self.trees.windows.get_mut(&surface) else {
            return;
        };
        if let TreeState::Waiting(timer) = tree.state {
            if self.event_loop.timer_is_set(timer) {
                return;
            }
            let message = "Lever's bridge gave no tree for the window in time";
            tree.state = TreeState::Unavailable(message.into());
            self.refuse_readers_of(surface, "unavailable", message);
        }
    }

    /// Handles requests on `crowbar_agent_tree_bridge_v1`.
    pub(crate) fn tree_bridge_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        version: u32,
        request: crowbar_agent_tree_bridge_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            crowbar_agent_tree_bridge_v1::Request::Update { id, window_id } => {
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.create(
                        id,
                        Cow::Borrowed(crowbar_agent_tree_update_v1::NAME),
                        Some(&crowbar_agent_tree_update_v1::INFO),
                        version,
                        ObjectKind::AgentTreeUpdate,
                    )?;
                }
                let surface = parse_window_id(window_id.trim());
                // A new change for a window supersedes one the bridge left
                // open for it, as after a send that did not go whole.
                for ((c, _), staged) in self.trees.staged.iter_mut() {
                    if *c == client_id && staged.surface == surface && !staged.dropped {
                        staged.drop_for("a newer change to the window superseded it");
                    }
                }
                let watched = surface.is_some_and(|s| self.trees.windows.contains_key(&s));
                let open = self
                    .trees
                    .staged
                    .iter()
                    .filter(|((c, _), staged)| *c == client_id && !staged.dropped)
                    .count();
                let fault = if surface.is_none() {
                    Some((
                        crowbar_agent_tree_update_v1::reason::INVALID_REQUEST,
                        "no such window".into(),
                    ))
                } else if !watched {
                    // Begun for a window no longer watched: never applied, even
                    // when the window is watched again before its commit.
                    Some((
                        crowbar_agent_tree_update_v1::reason::NOT_WATCHED,
                        "Fulcrum is not watching that window".into(),
                    ))
                } else if open >= CLIENT_TREE_UPDATES {
                    Some((
                        crowbar_agent_tree_update_v1::reason::INVALID_REQUEST,
                        format!("a bridge may have {CLIENT_TREE_UPDATES} changes open at once"),
                    ))
                } else {
                    None
                };
                self.trees.staged.insert(
                    (client_id, id.0),
                    Staged {
                        surface,
                        fault,
                        ..Staged::default()
                    },
                );
            }
            crowbar_agent_tree_bridge_v1::Request::Unavailable { window_id, message } => {
                if self.trees.bridge != Some((client_id, object_id)) {
                    return Ok(());
                }
                let Some(surface) = parse_window_id(window_id.trim()) else {
                    return Ok(());
                };
                let Some(tree) = self.trees.windows.get_mut(&surface) else {
                    return Ok(());
                };
                if let TreeState::Waiting(timer) = tree.state {
                    self.event_loop.cancel_timer(timer);
                }
                let message = cap(&message, MAX_MESSAGE_BYTES);
                tree.nodes.clear();
                tree.bytes = 0;
                tree.focus = 0;
                tree.state = TreeState::Unavailable(message.clone());
                self.refuse_readers_of(surface, "unavailable", &message);
            }
            crowbar_agent_tree_bridge_v1::Request::Destroy => {
                if self.trees.bridge == Some((client_id, object_id)) {
                    self.tree_bridge_gone();
                }
            }
        }
        Ok(())
    }

    /// The bridge went: every tree goes with it.
    fn tree_bridge_gone(&mut self) {
        self.trees.bridge = None;
        self.trees.staged.clear();
        let surfaces: Vec<_> = self.trees.windows.keys().copied().collect();
        for surface in surfaces {
            self.refuse_readers_of(
                surface,
                "unavailable",
                "Lever's bridge to the accessibility bus stopped",
            );
            if let Some(tree) = self.trees.windows.remove(&surface) {
                if let TreeState::Waiting(timer) = tree.state {
                    self.event_loop.cancel_timer(timer);
                }
                if let Some(timer) = tree.idle {
                    self.event_loop.cancel_timer(timer);
                }
            }
        }
    }

    /// Handles requests on `crowbar_agent_tree_update_v1`.
    pub(crate) fn tree_update_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_tree_update_v1::Request,
    ) {
        use crowbar_agent_tree_update_v1::{Request, reason};
        let key = (client_id, object_id);
        match request {
            Request::Node {
                id,
                parent,
                index,
                role,
                name,
                value,
                states,
                actions,
                x,
                y,
                width,
                height,
            } => {
                let Some(staged) = self.trees.staged.get_mut(&key) else {
                    return;
                };
                if staged.fault.is_some() {
                    return;
                }
                if staged.nodes.len() + staged.removes.len() >= STAGED_OPS {
                    staged.fault = Some((reason::TOO_LARGE, "too many nodes in one change".into()));
                } else if id == 0 || parent == id {
                    staged.fault = Some((reason::INVALID_REQUEST, format!("node {id} has a bad ID or parent")));
                } else if !valid_role(&role) {
                    staged.fault = Some((reason::INVALID_REQUEST, format!("node {id} has a bad role")));
                } else if name.len() > TREE_NAME_BYTES || value.len() > TREE_VALUE_BYTES {
                    staged.fault = Some((reason::TOO_LARGE, format!("node {id}'s name or value is too long")));
                } else if width < 0 || height < 0 {
                    staged.fault = Some((reason::INVALID_REQUEST, format!("node {id} has a negative size")));
                } else {
                    staged.nodes.push((
                        id,
                        Node {
                            parent,
                            index,
                            role,
                            name,
                            value,
                            states,
                            actions,
                            x,
                            y,
                            width,
                            height,
                        },
                    ));
                }
            }
            Request::Remove { id } => {
                let Some(staged) = self.trees.staged.get_mut(&key) else {
                    return;
                };
                if staged.fault.is_some() {
                    return;
                }
                if staged.nodes.len() + staged.removes.len() >= STAGED_OPS {
                    staged.fault = Some((reason::TOO_LARGE, "too many nodes in one change".into()));
                } else {
                    staged.removes.push(id);
                }
            }
            Request::Replace => {
                if let Some(staged) = self.trees.staged.get_mut(&key) {
                    staged.replace = true;
                }
            }
            Request::Commit { focus } => {
                let Some(staged) = self.trees.staged.remove(&key) else {
                    return;
                };
                let outcome = self.apply_tree_change(client_id, staged, focus);
                if let Some(client) = self.clients.get_mut(&client_id) {
                    match outcome {
                        Ok(nodes) => client.send(object_id, crowbar_agent_tree_update_v1::Event::Applied { nodes }),
                        Err((reason, message)) => client.send(
                            object_id,
                            crowbar_agent_tree_update_v1::Event::Refused {
                                reason,
                                message: cap(&message, MAX_MESSAGE_BYTES),
                            },
                        ),
                    }
                }
            }
            Request::Destroy => {
                self.trees.staged.remove(&key);
            }
        }
    }

    /// Applies one committed change to a watched window's tree, all or none,
    /// and sends what changed to each reader of it.
    fn apply_tree_change(&mut self, client_id: ClientId, staged: Staged, focus: u32) -> Result<u32, (u32, String)> {
        use crowbar_agent_tree_update_v1::reason;
        if self.trees.bridge.map(|(c, _)| c) != Some(client_id) {
            return Err((reason::NOT_WATCHED, "this is not the bound bridge".into()));
        }
        if let Some(fault) = staged.fault {
            return Err(fault);
        }
        let surface = staged.surface.expect("a change without a fault names a window");
        let Some(tree) = self.trees.windows.get(&surface) else {
            return Err((reason::NOT_WATCHED, "Fulcrum is not watching that window".into()));
        };
        // A lock or a share's end may have come in this turn, before the
        // watch is dropped at its end.
        if !self.some_thread_can_see(surface) {
            return Err((reason::NOT_WATCHED, "no share lets a thread see that window now".into()));
        }
        let mut nodes = if staged.replace {
            HashMap::new()
        } else {
            tree.nodes.clone()
        };
        for id in &staged.removes {
            nodes.remove(id);
        }
        let mut touched = Vec::with_capacity(staged.nodes.len());
        for (id, node) in staged.nodes {
            touched.push(id);
            nodes.insert(id, node);
        }
        // What no longer reaches the root goes, with what it held.
        let roots: Vec<u32> = nodes.iter().filter(|(_, n)| n.parent == 0).map(|(&id, _)| id).collect();
        if roots.len() != 1 {
            return Err((
                reason::INVALID_REQUEST,
                format!("a tree has one root, and this one has {}", roots.len()),
            ));
        }
        let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
        for (&id, node) in &nodes {
            if node.parent != 0 {
                children.entry(node.parent).or_default().push(id);
            }
        }
        let mut reached = HashSet::with_capacity(nodes.len());
        let mut queue = VecDeque::from([roots[0]]);
        while let Some(id) = queue.pop_front() {
            if reached.insert(id)
                && let Some(kids) = children.get(&id)
            {
                queue.extend(kids.iter().copied());
            }
        }
        nodes.retain(|id, _| reached.contains(id));
        if nodes.len() > TREE_NODES {
            return Err((reason::TOO_LARGE, format!("a tree holds at most {TREE_NODES} nodes")));
        }
        let bytes: usize = nodes.values().map(Node::bytes).sum();
        if bytes > TREE_BYTES {
            return Err((reason::TOO_LARGE, format!("a tree holds at most {TREE_BYTES} bytes")));
        }
        let focus = if nodes.contains_key(&focus) { focus } else { 0 };

        let tree = self.trees.windows.get_mut(&surface).expect("checked above");
        let removed: Vec<u32> = tree
            .nodes
            .keys()
            .filter(|id| !nodes.contains_key(id))
            .copied()
            .collect();
        let mut changed: Vec<u32> = touched
            .into_iter()
            .filter(|id| nodes.contains_key(id) && tree.nodes.get(id) != nodes.get(id))
            .collect();
        changed.sort_unstable();
        changed.dedup();
        let focus_changed = tree.focus != focus;
        let was_ready = matches!(tree.state, TreeState::Ready);
        if let TreeState::Waiting(timer) = tree.state {
            self.event_loop.cancel_timer(timer);
        }
        tree.nodes = nodes;
        tree.bytes = bytes;
        tree.focus = focus;
        tree.state = TreeState::Ready;
        let count = tree.nodes.len() as u32;

        // Parents before children, so a reader can build the tree as it goes.
        let order: BTreeMap<u32, usize> = tree.in_order().into_iter().enumerate().map(|(i, id)| (id, i)).collect();
        changed.sort_by_key(|id| order.get(id).copied().unwrap_or(usize::MAX));
        let events: Vec<_> = changed
            .iter()
            .filter_map(|id| tree.nodes.get(id).map(|n| n.event(*id)))
            .collect();
        let change_bytes: usize = changed
            .iter()
            .filter_map(|id| tree.nodes.get(id))
            .map(Node::bytes)
            .sum();

        let keys: Vec<_> = self
            .trees
            .readers
            .iter()
            .filter(|(_, r)| r.surface == surface)
            .map(|(k, r)| (*k, r.started, r.thread.clone()))
            .collect();
        for (key, started, thread) in keys {
            if !started || !was_ready {
                self.send_whole_tree(key, surface);
                continue;
            }
            // This reader's share may have ended in this turn while another
            // thread's still covers the window.
            if let Err((code, message)) = self.tree_change_gate(&thread, surface) {
                self.refuse_reader(key, code, message);
                continue;
            }
            if events.is_empty() && removed.is_empty() && !focus_changed {
                continue;
            }
            if !self.reader_has_room(key.0, change_bytes + 16 * removed.len()) {
                self.refuse_reader(key, "busy", "the reader has too much waiting; read again");
                continue;
            }
            if let Some(client) = self.clients.get_mut(&key.0) {
                for id in &removed {
                    client.send(key.1, crowbar_agent_tree_v1::Event::Removed { id: *id });
                }
                for event in &events {
                    client.send(key.1, clone_node_event(event));
                }
                client.send(key.1, crowbar_agent_tree_v1::Event::Done { focus });
            }
        }
        Ok(count)
    }

    fn trees_fingerprint(&self) -> u64 {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        self.locked().hash(&mut h);
        self.workspace.hash(&mut h);
        self.shares.state_fingerprint().hash(&mut h);
        for sock in self.thread_sockets.sockets.values() {
            sock.thread_id.hash(&mut h);
        }
        for o in &self.outputs {
            o.name.hash(&mut h);
            o.position.hash(&mut h);
            o.size.hash(&mut h);
        }
        self.windows.len().hash(&mut h);
        for w in &self.windows {
            w.surface.hash(&mut h);
            w.workspace.hash(&mut h);
            let rect = self.window_rect(w);
            (rect.x, rect.y, rect.width, rect.height).hash(&mut h);
            if self.trees.windows.contains_key(&w.surface) {
                self.watch_of(w.surface).hash_into(&mut h);
            }
        }
        h.finish()
    }

    /// Ends each read whose share has ended, whose window has gone, or which
    /// the lock now refuses; drops the tree of each window no thread may see;
    /// and tells the bridge of a watched window's new title or geometry.
    pub(crate) fn reconcile_trees(&mut self) {
        if self.trees.windows.is_empty() && self.trees.readers.is_empty() {
            self.trees.last_fingerprint = None;
            return;
        }
        let fingerprint = self.trees_fingerprint();
        if self.trees.last_fingerprint == Some(fingerprint) {
            return;
        }
        self.trees.last_fingerprint = Some(fingerprint);
        let readers: Vec<_> = self
            .trees
            .readers
            .iter()
            .map(|(k, r)| (*k, r.thread.clone(), r.surface, r.started))
            .collect();
        for (key, thread, surface, started) in readers {
            let gate = if started {
                self.tree_change_gate(&thread, surface)
            } else {
                self.tree_read_gate(&thread, surface)
            };
            if let Err((code, message)) = gate {
                self.refuse_reader(key, code, message);
            }
        }
        let surfaces: Vec<_> = self.trees.windows.keys().copied().collect();
        for surface in surfaces {
            let exists = self.windows.iter().any(|w| w.surface == surface);
            // Locked, only a thread's own window is still seen.
            if !exists || !self.some_thread_can_see(surface) {
                self.refuse_readers_of(surface, "not_shared", "no share lets a thread see the window");
                self.unwatch_tree(surface);
                continue;
            }
            let watch = self.watch_of(surface);
            if let Some(tree) = self.trees.windows.get_mut(&surface)
                && tree.told != watch
            {
                tree.told = watch.clone();
                self.send_watch(surface, &watch);
            }
        }
    }

    /// Forgets what a client held: its reads, its staged changes, and, for
    /// Lever's connection, the bridge and every tree.
    pub(crate) fn forget_client_trees(&mut self, client_id: ClientId) {
        let keys: Vec<_> = self
            .trees
            .readers
            .keys()
            .filter(|(c, _)| *c == client_id)
            .copied()
            .collect();
        for key in keys {
            self.forget_reader(key);
        }
        self.trees.staged.retain(|(c, _), _| *c != client_id);
        if self.trees.bridge.is_some_and(|(c, _)| c == client_id) {
            self.tree_bridge_gone();
        }
    }
}

impl Watch {
    fn hash_into(&self, h: &mut impl Hasher) {
        self.pid.hash(h);
        self.title.hash(h);
        self.alike.hash(h);
        self.geometry.hash(h);
        self.surface.hash(h);
    }
}

fn clone_node_event(event: &crowbar_agent_tree_v1::Event) -> crowbar_agent_tree_v1::Event {
    match event {
        crowbar_agent_tree_v1::Event::Node {
            id,
            parent,
            index,
            role,
            name,
            value,
            states,
            actions,
            x,
            y,
            width,
            height,
        } => crowbar_agent_tree_v1::Event::Node {
            id: *id,
            parent: *parent,
            index: *index,
            role: role.clone(),
            name: name.clone(),
            value: value.clone(),
            states: *states,
            actions: *actions,
            x: *x,
            y: *y,
            width: *width,
            height: *height,
        },
        crowbar_agent_tree_v1::Event::Removed { id } => crowbar_agent_tree_v1::Event::Removed { id: *id },
        crowbar_agent_tree_v1::Event::Done { focus } => crowbar_agent_tree_v1::Event::Done { focus: *focus },
        crowbar_agent_tree_v1::Event::Refused { reason, message } => crowbar_agent_tree_v1::Event::Refused {
            reason: *reason,
            message: message.clone(),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_role_is_an_accesskit_role_name() {
        assert!(valid_role("button"));
        assert!(valid_role("check_box"));
        assert!(valid_role("heading2"));
        assert!(!valid_role(""));
        assert!(!valid_role("Button"));
        assert!(!valid_role("push button"));
        assert!(!valid_role(&"a".repeat(TREE_ROLE_BYTES + 1)));
    }

    #[test]
    fn text_is_capped_on_a_character_boundary() {
        assert_eq!(cap("héllo", 2), "h");
        assert_eq!(cap("héllo", 3), "hé");
        assert_eq!(cap("hi", 10), "hi");
    }

    #[test]
    fn a_tree_is_ordered_from_its_root_in_each_parents_order() {
        let node = |parent, index| Node {
            parent,
            index,
            role: "button".into(),
            name: String::new(),
            value: String::new(),
            states: 0,
            actions: 0,
            x: 0,
            y: 0,
            width: 0,
            height: 0,
        };
        let tree = WindowTree {
            nodes: HashMap::from([(5, node(1, 1)), (1, node(0, 0)), (3, node(1, 0)), (9, node(3, 0))]),
            focus: 0,
            bytes: 0,
            state: TreeState::Ready,
            told: Watch {
                pid: 0,
                title: String::new(),
                alike: 1,
                geometry: (0, 0, 0, 0),
                surface: (0, 0),
            },
            idle: None,
        };
        assert_eq!(tree.in_order(), vec![1, 3, 5, 9]);
    }
}
