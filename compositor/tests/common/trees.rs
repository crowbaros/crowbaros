//! Real Wayland clients for a window's tree of controls (#530): what Lever's
//! bridge is told and gives (on [`super::capture::LeverWayland`]), and a
//! reader on a thread's socket (`crowbar_agent_ops_v1.read_tree`).
#![allow(dead_code, reason = "not all integration binaries use every helper")]

use std::{
    collections::BTreeMap,
    path::Path,
    time::{Duration, Instant},
};

use fulcrum_wire::{
    ArgReader, NewId,
    protocol::{
        crowbar_agent_v1::{crowbar_agent_ops_v1, crowbar_agent_tree_update_v1, crowbar_agent_tree_v1},
        wayland::wl_display,
    },
};

use super::capture::{RawWayland, WireFailure};

const DISPLAY_ID: u32 = 1;
const DEFAULT_TIMEOUT: Duration = super::WAIT;

/// What Fulcrum tells Lever's bridge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum BridgeEvent {
    Watch {
        window_id: String,
        pid: u32,
        title: String,
        alike: u32,
        geometry: (i32, i32, i32, i32),
        surface: (i32, i32),
    },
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
    Unwatch {
        window_id: String,
    },
}

/// Fulcrum's answer to one change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum UpdateOutcome {
    Applied(u32),
    Refused(u32, String),
}

/// One node, as the bridge gives it and a reader is sent it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct TreeNode {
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

impl TreeNode {
    pub(crate) fn new(id: u32, parent: u32, index: u32, role: &str, name: &str) -> Self {
        Self {
            id,
            parent,
            index,
            role: role.into(),
            name: name.into(),
            value: String::new(),
            states: 0,
            actions: 0,
            rect: (0, 0, 10, 10),
        }
    }

    pub(crate) fn request(&self) -> crowbar_agent_tree_update_v1::Request {
        crowbar_agent_tree_update_v1::Request::Node {
            id: self.id,
            parent: self.parent,
            index: self.index,
            role: self.role.clone(),
            name: self.name.clone(),
            value: self.value.clone(),
            states: self.states,
            actions: self.actions,
            x: self.rect.0,
            y: self.rect.1,
            width: self.rect.2,
            height: self.rect.3,
        }
    }
}

/// What a reader is sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum TreeEvent {
    Node(TreeNode),
    Removed(u32),
    Commands(String),
    Revision(String),
    Done(u32),
    Refused(u32, String),
}

/// A program on a thread's socket that reads trees.
pub(crate) struct TreeReader {
    raw: RawWayland,
    ops_id: u32,
    reads: BTreeMap<u32, Vec<TreeEvent>>,
}

impl TreeReader {
    pub(crate) fn connect(path: &Path) -> Result<Self, WireFailure> {
        Self::connect_version(path, crowbar_agent_ops_v1::VERSION)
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
        while raw
            .next_event(DEFAULT_TIMEOUT)?
            .ok_or(WireFailure::Timeout("tree reader initial roundtrip"))?
            .header
            .object
            != sync_id
        {}
        let ops_id = raw.bind_global(crowbar_agent_ops_v1::NAME, version)?;
        let mut reader = Self {
            raw,
            ops_id,
            reads: BTreeMap::new(),
        };
        reader.roundtrip()?;
        Ok(reader)
    }

    /// Starts reading `window_id`'s tree, and gives the read's object.
    pub(crate) fn read(&mut self, window_id: &str) -> Result<u32, WireFailure> {
        let id = self.raw.alloc_id();
        self.raw.send(
            self.ops_id,
            crowbar_agent_ops_v1::Request::ReadTree {
                id: NewId(id),
                window_id: window_id.to_string(),
            },
        )?;
        self.reads.insert(id, Vec::new());
        self.roundtrip()?;
        Ok(id)
    }

    /// Stops a read.
    pub(crate) fn stop(&mut self, read: u32) -> Result<(), WireFailure> {
        self.raw.send(read, crowbar_agent_tree_v1::Request::Destroy)?;
        self.reads.remove(&read);
        self.roundtrip()
    }

    fn handle(&mut self, msg: fulcrum_wire::Incoming) {
        let Some(events) = self.reads.get_mut(&msg.header.object) else {
            return;
        };
        let mut reader = ArgReader::new(&msg.body, self.raw.fds());
        let Ok(event) = crowbar_agent_tree_v1::Event::decode(msg.header.opcode, &mut reader) else {
            return;
        };
        events.push(match event {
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
            } => TreeEvent::Node(TreeNode {
                id,
                parent,
                index,
                role,
                name,
                value,
                states,
                actions,
                rect: (x, y, width, height),
            }),
            crowbar_agent_tree_v1::Event::Removed { id } => TreeEvent::Removed(id),
            crowbar_agent_tree_v1::Event::Commands { names } => TreeEvent::Commands(names),
            crowbar_agent_tree_v1::Event::Revision { revision } => TreeEvent::Revision(revision),
            crowbar_agent_tree_v1::Event::Done { focus } => TreeEvent::Done(focus),
            crowbar_agent_tree_v1::Event::Refused { reason, message } => TreeEvent::Refused(reason, message),
        });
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
                return Err(WireFailure::Timeout("tree reader roundtrip"));
            }
            let Some(msg) = self.raw.next_event(deadline - now)? else {
                return Err(WireFailure::Timeout("tree reader roundtrip"));
            };
            if msg.header.object == sync_id {
                return Ok(());
            }
            self.handle(msg);
        }
    }

    /// Waits up to `timeout` for events, and gives what a read has been sent
    /// since this was last asked.
    pub(crate) fn take(&mut self, read: u32, timeout: Duration) -> Result<Vec<TreeEvent>, WireFailure> {
        let deadline = Instant::now() + timeout;
        loop {
            let now = Instant::now();
            if now >= deadline {
                break;
            }
            match self.raw.next_event((deadline - now).min(Duration::from_millis(50)))? {
                Some(msg) => self.handle(msg),
                None => {
                    if self.reads.get(&read).is_some_and(|e| {
                        e.iter()
                            .any(|e| matches!(e, TreeEvent::Done(_) | TreeEvent::Refused(..)))
                    }) {
                        break;
                    }
                }
            }
        }
        self.roundtrip()?;
        Ok(self.reads.get_mut(&read).map_or_default(std::mem::take))
    }
}

/// The refusal in `events`, if any.
pub(crate) fn refusal(events: &[TreeEvent]) -> Option<(u32, String)> {
    events.iter().find_map(|e| match e {
        TreeEvent::Refused(reason, message) => Some((*reason, message.clone())),
        _ => None,
    })
}

/// The nodes in `events`.
pub(crate) fn nodes(events: &[TreeEvent]) -> Vec<TreeNode> {
    events
        .iter()
        .filter_map(|e| match e {
            TreeEvent::Node(n) => Some(n.clone()),
            _ => None,
        })
        .collect()
}
