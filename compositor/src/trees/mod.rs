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
    collections::{HashMap, VecDeque},
    hash::{Hash, Hasher},
    time::Duration,
};

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_tree_update_v1, crowbar_agent_tree_v1};

use crate::{
    limits::{TREE_NAME_BYTES, TREE_NODES, TREE_ROLE_BYTES},
    model::trees::{Node, Staged, Trees, Watch, WindowTree},
};

pub(crate) const TREE_BRIDGE_VERSION: u32 = 1;
/// How long a reader waits for the bridge's first tree of a window before it
/// is told none came.
pub(crate) const TREE_WAIT: Duration = Duration::from_secs(5);
/// How long a window no thread is reading stays watched: long enough that an
/// Agent reading a window again soon finds its tree held.
pub(crate) const TREE_IDLE: Duration = Duration::from_secs(30);
/// What each node costs against [`TREE_BYTES`], besides its text.
const NODE_OVERHEAD: usize = 64;
/// The most `node` and `remove` requests one update may stage.
const STAGED_OPS: usize = 2 * TREE_NODES;
/// A reader whose client already has this much waiting is not sent a tree
/// or a change: it is refused as busy, and may read again.
const READER_BACKPRESSURE: usize = 768 * 1024;
const MAX_MESSAGE_BYTES: usize = 256;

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

impl Staged {
    /// Lets go of what the change holds; its commit is refused with `why`.
    fn drop_for(&mut self, why: &str) {
        self.nodes = Vec::new();
        self.removes = Vec::new();
        self.dropped = true;
        self.fault = Some((crowbar_agent_tree_update_v1::reason::NOT_WATCHED, why.into()));
    }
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

mod bridge;
mod readers;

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
    use crate::model::trees::Node;
    use crate::model::trees::TreeState;
    use crate::model::trees::Watch;
    use crate::model::trees::WindowTree;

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
