use std::{collections::HashMap, rc::Rc, time::Duration};

use crate::{
    event_loop::TimerId,
    model::ids::{ClientId, SurfaceId},
};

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

/// What the bridge was last told of a watched window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Watch {
    pub(crate) pid: u32,
    pub(crate) title: String,
    /// How many of the process's windows have the title, this one included.
    pub(crate) alike: u32,
    pub(crate) geometry: (i32, i32, i32, i32),
    pub(crate) surface: (i32, i32),
}

#[derive(Debug)]
pub(crate) enum TreeState {
    /// Asked for, and not yet given: readers wait, until the timer.
    Waiting(TimerId),
    Ready,
    /// The bridge said it can give no tree for the window, or gave none in
    /// time.
    Unavailable(String),
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Tree {
    pub(crate) nodes: HashMap<u32, Node>,
    pub(crate) focus: u32,
    pub(crate) bytes: usize,
    pub(crate) commands: String,
    pub(crate) stamp: u32,
    pub(crate) revision: String,
}

pub(crate) const UNKNOWN_RESULT: &str = "The app did not confirm the action. Check the result before trying again.";

pub(crate) struct TreeAct {
    pub(crate) revision: String,
    pub(crate) command: String,
    pub(crate) node: u32,
    pub(crate) action: u32,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Receiver {
    App(ClientId, u32),
    Bridge(ClientId, u32),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) struct TreeTarget {
    pub(crate) receiver: Receiver,
    pub(crate) stamp: u32,
    pub(crate) point: (i32, i32),
}

#[derive(Debug, Default)]
struct AppTree {
    client: ClientId,
    receiver: Option<u32>,
    latest: Rc<Tree>,
    current: Option<Rc<Tree>>,
    pending_error_object: Option<u32>,
}

/// A watched window's tree.
#[derive(Debug)]
pub(crate) struct WindowTree {
    pub(crate) contents: Rc<Tree>,
    pub(crate) state: TreeState,
    pub(crate) told: Watch,
    /// Set while no thread reads the window: it is dropped when it runs out.
    pub(crate) idle: Option<TimerId>,
}

/// One live read on a thread's socket.
#[derive(Debug)]
pub(crate) struct Reader {
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    /// Whether the whole tree has been sent; changes follow it.
    pub(crate) started: bool,
}

/// One change the bridge is making, not yet committed.
#[derive(Debug, Default)]
pub(crate) struct Staged {
    pub(crate) surface: Option<SurfaceId>,
    pub(crate) nodes: Vec<(u32, Node)>,
    pub(crate) removes: Vec<u32>,
    pub(crate) stamp: u32,
    /// Whether the change is the whole tree.
    pub(crate) replace: bool,
    /// Whether it was dropped for a newer change to its window, or because
    /// its window is no longer watched: it holds nothing, counts against no
    /// bound, and its commit is refused.
    pub(crate) dropped: bool,
    /// Why the change will be refused at commit, once something is wrong.
    pub(crate) fault: Option<(u32, String)>,
}

#[derive(Default)]
pub(crate) struct Trees {
    windows: HashMap<SurfaceId, WindowTree>,
    apps: HashMap<SurfaceId, AppTree>,
    readers: HashMap<(ClientId, u32), Reader>,
    staged: HashMap<(ClientId, u32), Staged>,
    bridge: Option<(ClientId, u32)>,
    last_fingerprint: Option<u64>,
    /// How long a read waits for the bridge, and a window no one reads stays
    /// watched: [`TREE_WAIT`] and [`TREE_IDLE`], unless a test sets them.
    timeouts: Option<(Duration, Duration)>,
}

impl Trees {
    pub(crate) fn stage_app_tree(&mut self, client: ClientId, surface: SurfaceId, object: u32) -> Option<&mut Tree> {
        if !self.apps.contains_key(&surface)
            && self.apps.values().filter(|t| t.client == client).count() >= super::limits::CLIENT_APP_TREES
        {
            return None;
        }
        let app = self.apps.entry(surface).or_insert_with(|| AppTree {
            client,
            ..AppTree::default()
        });
        let tree = Rc::make_mut(&mut app.latest);
        if app.pending_error_object.replace(object) != Some(object) {
            tree.stamp = 0;
        }
        Some(tree)
    }

    pub(crate) fn release_app_tree_binding(&mut self, client: ClientId, object: u32) {
        for app in self.apps.values_mut() {
            if app.client == client {
                if app.pending_error_object == Some(object) {
                    app.pending_error_object = Some(fulcrum_wire::client::DISPLAY_ID);
                }
                if app.receiver == Some(object) {
                    app.receiver = None;
                }
            }
        }
    }

    pub(crate) fn pending_app_tree(&mut self, surface: SurfaceId) -> Option<(u32, &mut Rc<Tree>)> {
        let app = self.apps.get_mut(&surface)?;
        let object = app.pending_error_object.take()?;
        app.receiver = (app.latest.stamp != 0 && object != fulcrum_wire::client::DISPLAY_ID).then_some(object);
        Some((object, &mut app.latest))
    }

    pub(crate) fn receiver(&self, surface: SurfaceId) -> Option<Receiver> {
        if let Some(app) = self.apps.get(&surface)
            && let Some(current) = app.current.as_ref()
        {
            return Rc::ptr_eq(&app.latest, current).then_some(Receiver::App(app.client, app.receiver?));
        }
        let (client, object) = self.bridge?;
        self.watches(surface).then_some(Receiver::Bridge(client, object))
    }

    pub(crate) fn apply_app_tree(&mut self, surface: SurfaceId, tree: Rc<Tree>) {
        if let Some(app) = self.apps.get_mut(&surface) {
            app.current = Some(tree);
        }
    }

    pub(crate) fn forget_app_tree(&mut self, surface: SurfaceId) {
        self.apps.remove(&surface);
    }

    pub(crate) fn current(&self, surface: SurfaceId) -> Option<&Rc<Tree>> {
        self.apps
            .get(&surface)
            .and_then(|app| app.current.as_ref())
            .or_else(|| {
                let watched = self.tree(surface)?;
                matches!(watched.state, TreeState::Ready).then_some(&watched.contents)
            })
    }

    /// Takes other waits than [`TREE_WAIT`] and [`TREE_IDLE`], as a test does.
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn set_timeouts(&mut self, wait: Duration, idle: Duration) {
        self.timeouts = Some((wait, idle));
    }

    /// How long a read waits for the bridge's first tree of a window.
    pub(crate) fn wait(&self) -> Duration {
        self.timeouts.map_or(TREE_WAIT, |t| t.0)
    }

    /// How long a window no thread is reading stays watched.
    pub(crate) fn idle(&self) -> Duration {
        self.timeouts.map_or(TREE_IDLE, |t| t.1)
    }

    /// Whether a window's tree is watched.
    pub(crate) fn watches(&self, surface: SurfaceId) -> bool {
        self.windows.contains_key(&surface)
    }

    pub(crate) fn watches_nothing(&self) -> bool {
        self.windows.is_empty()
    }

    /// Every window whose tree is watched.
    pub(crate) fn watched(&self) -> Vec<SurfaceId> {
        self.windows.keys().copied().collect()
    }

    /// Starts watching a window's tree.
    pub(crate) fn watch(&mut self, surface: SurfaceId, tree: WindowTree) {
        self.windows.insert(surface, tree);
    }

    /// Stops watching a window's tree, and hands back what was held of it.
    pub(crate) fn unwatch(&mut self, surface: SurfaceId) -> Option<WindowTree> {
        self.windows.remove(&surface)
    }

    pub(crate) fn tree(&self, surface: SurfaceId) -> Option<&WindowTree> {
        self.windows.get(&surface)
    }

    pub(crate) fn tree_mut(&mut self, surface: SurfaceId) -> Option<&mut WindowTree> {
        self.windows.get_mut(&surface)
    }

    pub(crate) fn has_readers(&self) -> bool {
        !self.readers.is_empty()
    }

    /// Whether any reader reads a window's tree.
    pub(crate) fn is_read(&self, surface: SurfaceId) -> bool {
        self.readers.values().any(|r| r.surface == surface)
    }

    /// How many readers a client holds.
    pub(crate) fn readers_of(&self, client_id: ClientId) -> usize {
        self.readers.keys().filter(|(c, _)| *c == client_id).count()
    }

    /// Every reader: its client and object, its thread, the window it reads,
    /// and whether it has been sent a tree.
    pub(crate) fn readers(&self) -> Vec<((ClientId, u32), String, SurfaceId, bool)> {
        self.readers
            .iter()
            .map(|(k, r)| (*k, r.thread.clone(), r.surface, r.started))
            .collect()
    }

    /// The readers of one window's tree: each one's client and object,
    /// whether it has been sent a tree, and its thread.
    pub(crate) fn readers_of_window(&self, surface: SurfaceId) -> Vec<((ClientId, u32), bool, String)> {
        self.readers
            .iter()
            .filter(|(_, r)| r.surface == surface)
            .map(|(k, r)| (*k, r.started, r.thread.clone()))
            .collect()
    }

    /// The readers of one window's tree, by client and object.
    pub(crate) fn reader_keys_reading(&self, surface: SurfaceId) -> Vec<(ClientId, u32)> {
        self.readers
            .iter()
            .filter(|(_, r)| r.surface == surface)
            .map(|(k, _)| *k)
            .collect()
    }

    /// The readers a client holds, by client and object.
    pub(crate) fn reader_keys_of(&self, client_id: ClientId) -> Vec<(ClientId, u32)> {
        self.readers.keys().filter(|(c, _)| *c == client_id).copied().collect()
    }

    pub(crate) fn add_reader(&mut self, key: (ClientId, u32), reader: Reader) {
        self.readers.insert(key, reader);
    }

    pub(crate) fn reader(&self, key: (ClientId, u32)) -> Option<&Reader> {
        self.readers.get(&key)
    }

    pub(crate) fn reader_mut(&mut self, key: (ClientId, u32)) -> Option<&mut Reader> {
        self.readers.get_mut(&key)
    }

    /// A reader that is gone.
    pub(crate) fn take_reader(&mut self, key: (ClientId, u32)) -> Option<Reader> {
        self.readers.remove(&key)
    }

    /// An update the bridge has begun.
    pub(crate) fn stage(&mut self, key: (ClientId, u32), staged: Staged) {
        self.staged.insert(key, staged);
    }

    /// How many updates a client has begun that still stand.
    pub(crate) fn open_staged_of(&self, client_id: ClientId) -> usize {
        self.staged
            .iter()
            .filter(|((c, _), staged)| *c == client_id && !staged.dropped)
            .count()
    }

    pub(crate) fn staged_mut(&mut self, key: (ClientId, u32)) -> Option<&mut Staged> {
        self.staged.get_mut(&key)
    }

    /// An update that is finished or given up.
    pub(crate) fn take_staged(&mut self, key: (ClientId, u32)) -> Option<Staged> {
        self.staged.remove(&key)
    }

    /// Every update the bridge has begun, with the client and object it is
    /// made on.
    pub(crate) fn all_staged_mut(&mut self) -> impl Iterator<Item = (&(ClientId, u32), &mut Staged)> {
        self.staged.iter_mut()
    }

    pub(crate) fn forget_all_staged(&mut self) {
        self.staged.clear();
    }

    /// Lets go of every update a client had begun.
    pub(crate) fn forget_staged_of(&mut self, client_id: ClientId) {
        self.staged.retain(|(c, _), _| *c != client_id);
    }

    /// Lever's bridge: its client and its object.
    pub(crate) fn bridge(&self) -> Option<(ClientId, u32)> {
        self.bridge
    }

    pub(crate) fn set_bridge(&mut self, bridge: Option<(ClientId, u32)>) {
        self.bridge = bridge;
    }

    /// What the windows and shares were when the trees were last reconciled.
    pub(crate) fn last_fingerprint(&self) -> Option<u64> {
        self.last_fingerprint
    }

    pub(crate) fn set_last_fingerprint(&mut self, fingerprint: Option<u64>) {
        self.last_fingerprint = fingerprint;
    }
}

/// How long a reader waits for the bridge's first tree of a window before it
/// is told none came.
pub(crate) const TREE_WAIT: Duration = Duration::from_secs(5);

/// How long a window no thread is reading stays watched: long enough that an
/// Agent reading a window again soon finds its tree held.
pub(crate) const TREE_IDLE: Duration = Duration::from_secs(30);
