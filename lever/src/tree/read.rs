//! A read of a window's tree on a thread's Wayland socket (#530), as any
//! program the thread runs may read it: `crowbar_agent_ops_v1.read_tree`.
//!
//! A read waits while Fulcrum asks Lever's own bridge for the tree, so the
//! caller polls it, and keeps Lever's loop turning between polls.

use std::{collections::BTreeMap, path::Path, time::Instant};

use fulcrum_wire::{
    ArgReader, NewId,
    protocol::crowbar_agent_v1::{crowbar_agent_ops_v1, crowbar_agent_tree_v1},
};

use crate::{
    agent_ops::{connect_thread_ops, map_wire_send_error},
    fulcrum::FulcrumError,
    wayland::RawWayland,
};

/// One control, as Fulcrum holds it: its place in the window's own logical
/// coordinates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReadNode {
    pub id: u32,
    pub parent: u32,
    pub index: u32,
    pub role: String,
    pub name: String,
    pub value: String,
    pub states: u32,
    pub actions: u32,
    pub rect: (i32, i32, i32, i32),
}

/// A whole tree, as it was when Fulcrum said done.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TreeSnapshot {
    pub revision: String,
    pub nodes: BTreeMap<u32, ReadNode>,
    pub focus: u32,
    pub commands: Vec<String>,
}

impl TreeSnapshot {
    /// The root, then each node under it in its parent's order, with its
    /// depth.
    pub fn in_order(&self) -> Vec<(usize, &ReadNode)> {
        let mut children: BTreeMap<u32, Vec<&ReadNode>> = BTreeMap::new();
        let mut roots = Vec::new();
        for node in self.nodes.values() {
            if node.parent == 0 || !self.nodes.contains_key(&node.parent) {
                roots.push(node);
            } else {
                children.entry(node.parent).or_default().push(node);
            }
        }
        for kids in children.values_mut() {
            kids.sort_by_key(|n| (n.index, n.id));
        }
        let mut out = Vec::with_capacity(self.nodes.len());
        let mut stack: Vec<(usize, &ReadNode)> = roots.into_iter().rev().map(|n| (0, n)).collect();
        while let Some((depth, node)) = stack.pop() {
            out.push((depth, node));
            if let Some(kids) = children.get(&node.id) {
                stack.extend(kids.iter().rev().map(|k| (depth + 1, *k)));
            }
        }
        out
    }
}

/// A read in progress.
pub struct TreeRead {
    raw: RawWayland,
    read_id: u32,
    tree: TreeSnapshot,
}

/// Fulcrum's refusal, as Lever's tools say it.
fn refusal(reason: u32, message: String) -> FulcrumError {
    use crowbar_agent_tree_v1::reason;
    match reason {
        reason::NOT_SHARED => FulcrumError::NotShared,
        reason::LOCKED => FulcrumError::Locked,
        reason::NOT_FOUND => FulcrumError::NotFound(message),
        reason::INVALID_REQUEST => FulcrumError::InvalidRequest(message),
        _ => FulcrumError::Unavailable(message),
    }
}

impl TreeRead {
    /// Connects to the thread's socket and asks for `window_id`'s tree.
    pub fn start(socket_path: &Path, window_id: &str, deadline: Instant) -> Result<Self, FulcrumError> {
        let (mut raw, ops_id) = connect_thread_ops(socket_path, deadline)?;
        let read_id = raw.alloc_id();
        raw.send(
            ops_id,
            crowbar_agent_ops_v1::Request::ReadTree {
                id: NewId(read_id),
                window_id: window_id.to_string(),
            },
            deadline,
        )
        .map_err(map_wire_send_error)?;
        Ok(Self {
            raw,
            read_id,
            tree: TreeSnapshot::default(),
        })
    }

    /// Reads what Fulcrum has sent until `until`: the whole tree once it has
    /// all come, or None while it has not.
    pub fn poll(&mut self, until: Instant) -> Result<Option<TreeSnapshot>, FulcrumError> {
        loop {
            let Some(msg) = self
                .raw
                .next_event(until)
                .map_err(|e| FulcrumError::Unavailable(e.to_string()))?
            else {
                return Ok(None);
            };
            if msg.header.object != self.read_id {
                continue;
            }
            let mut reader = ArgReader::new(&msg.body, self.raw.fds());
            let event = crowbar_agent_tree_v1::Event::decode(msg.header.opcode, &mut reader)
                .map_err(|e| FulcrumError::Unavailable(e.to_string()))?;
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
                } => {
                    self.tree.nodes.insert(
                        id,
                        ReadNode {
                            id,
                            parent,
                            index,
                            role,
                            name,
                            value,
                            states,
                            actions,
                            rect: (x, y, width, height),
                        },
                    );
                }
                crowbar_agent_tree_v1::Event::Removed { id } => {
                    self.tree.nodes.remove(&id);
                }
                crowbar_agent_tree_v1::Event::Commands { names } => {
                    self.tree.commands = names.lines().map(str::to_owned).collect();
                }
                crowbar_agent_tree_v1::Event::Revision { revision } => self.tree.revision = revision,
                crowbar_agent_tree_v1::Event::Done { focus } => {
                    self.tree.focus = focus;
                    return Ok(Some(self.tree.clone()));
                }
                crowbar_agent_tree_v1::Event::Refused { reason, message } => {
                    return Err(refusal(reason, message));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: u32, parent: u32, index: u32) -> ReadNode {
        ReadNode {
            id,
            parent,
            index,
            role: "button".into(),
            name: String::new(),
            value: String::new(),
            states: 0,
            actions: 0,
            rect: (0, 0, 1, 1),
        }
    }

    #[test]
    fn a_tree_reads_from_its_root_depth_first_in_each_parents_order() {
        let tree = TreeSnapshot {
            nodes: [node(1, 0, 0), node(5, 1, 1), node(3, 1, 0), node(9, 3, 0)]
                .into_iter()
                .map(|n| (n.id, n))
                .collect(),
            ..TreeSnapshot::default()
        };
        let order: Vec<(usize, u32)> = tree.in_order().into_iter().map(|(d, n)| (d, n.id)).collect();
        assert_eq!(order, vec![(0, 1), (1, 3), (2, 9), (1, 5)]);
    }

    #[test]
    fn fulcrums_refusals_are_lever_errors() {
        use crowbar_agent_tree_v1::reason;
        assert!(matches!(
            refusal(reason::NOT_SHARED, String::new()),
            FulcrumError::NotShared
        ));
        assert!(matches!(refusal(reason::LOCKED, String::new()), FulcrumError::Locked));
        assert!(matches!(
            refusal(reason::NOT_FOUND, "x".into()),
            FulcrumError::NotFound(_)
        ));
        assert!(matches!(refusal(reason::UNAVAILABLE, "x".into()), FulcrumError::Unavailable(m) if m == "x"));
        assert!(matches!(
            refusal(reason::BUSY, "x".into()),
            FulcrumError::Unavailable(_)
        ));
    }
}
