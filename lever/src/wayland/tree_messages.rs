//! What Fulcrum and Lever's tree bridge say to each other over
//! `crowbar_agent_tree_bridge_v1` (#530).

/// What Fulcrum says of a window it wants a tree for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Watch {
    pub window_id: String,
    pub pid: u32,
    pub title: String,
    /// How many of the process's windows have this title, this one among
    /// them, as Fulcrum counts them, shared or not.
    pub alike: u32,
    /// The window's geometry within its surface: corner and size.
    pub geometry: (i32, i32, i32, i32),
    pub surface: (i32, i32),
    /// The display scale this window draws at, in 120ths (120 = 1.0x,
    /// 180 = 1.5x, 240 = 2.0x). Toolkits like GPUI/AccessKit report AT-SPI
    /// extents in device pixels rather than logical pixels.
    pub scale_120: u32,
}

/// One node as Fulcrum's tree carries it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutNode {
    pub id: u32,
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

/// What the bridge tells Fulcrum.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// The tree of a window, or what changed in it. When `replace`, it is
    /// the whole tree, and Fulcrum drops what it held first.
    Give {
        window_id: String,
        nodes: Vec<OutNode>,
        removes: Vec<u32>,
        focus: u32,
        replace: bool,
        stamp: u32,
    },
    Ready {
        serial: u32,
    },
    Finished {
        serial: u32,
        accepted: u32,
    },
    /// No tree can be read for the window, and why.
    Unavailable {
        window_id: String,
        message: String,
    },
}

impl Output {
    /// Whether this is a change, not the whole tree: one that did not reach
    /// Fulcrum is followed at once by the whole tree, since what came after it
    /// assumed it; a whole tree that did not is given again at the next read.
    pub fn is_change(&self) -> bool {
        matches!(self, Output::Give { replace: false, .. })
    }

    /// The window this is for.
    pub fn window_id(&self) -> Option<&str> {
        match self {
            Output::Ready { .. } | Output::Finished { .. } => None,
            Output::Give { window_id, .. } | Output::Unavailable { window_id, .. } => Some(window_id),
        }
    }
}

/// Scale of 1.0 in Fulcrum's 120ths representation.
pub const SCALE_ONE: u32 = 120;
