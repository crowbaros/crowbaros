use std::{collections::HashMap, time::Duration};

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

/// A watched window's tree.
#[derive(Debug)]
pub(crate) struct WindowTree {
    pub(crate) nodes: HashMap<u32, Node>,
    pub(crate) focus: u32,
    pub(crate) bytes: usize,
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
    pub(crate) windows: HashMap<SurfaceId, WindowTree>,
    pub(crate) readers: HashMap<(ClientId, u32), Reader>,
    pub(crate) staged: HashMap<(ClientId, u32), Staged>,
    pub(crate) bridge: Option<(ClientId, u32)>,
    pub(crate) last_fingerprint: Option<u64>,
    /// How long a read waits for the bridge, and a window no one reads stays
    /// watched: [`TREE_WAIT`] and [`TREE_IDLE`], unless a test sets them.
    pub(crate) timeouts: Option<(Duration, Duration)>,
}

/// How long a reader waits for the bridge's first tree of a window before it
/// is told none came.
pub(crate) const TREE_WAIT: Duration = Duration::from_secs(5);

/// How long a window no thread is reading stays watched: long enough that an
/// Agent reading a window again soon finds its tree held.
pub(crate) const TREE_IDLE: Duration = Duration::from_secs(30);
