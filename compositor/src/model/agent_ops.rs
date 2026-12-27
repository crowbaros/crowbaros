use std::collections::{BTreeMap, HashMap, HashSet};

use crate::{
    event_loop::TimerId,
    model::ids::{ClientId, SurfaceId},
};

/// Where an Agent input/wait op sends its asynchronous completion or refusal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AgentOpReplyTarget {
    /// Wayland `crowbar_agent_op_v1` object on a thread's socket.
    Wayland { client_id: ClientId, object_id: u32 },
    /// An event from a thread's virtual keyboard or pointer, in the queue
    /// with this number (`virtual_input.rs`). It cannot be refused aloud: the
    /// answer only lets the queue go on.
    Virtual { queue: u64 },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContextStateSnapshot {
    pub(crate) workspace: u32,
    pub(crate) active_window: Option<String>,
    pub(crate) locked: bool,
    pub(crate) pointer_display: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContextDisplaySnapshot {
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) scale: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContextWindowSnapshot {
    pub(crate) app_id: String,
    pub(crate) title: String,
    pub(crate) workspace: u32,
    pub(crate) display: Option<String>,
    pub(crate) mode: u32,
    pub(crate) x: i32,
    pub(crate) y: i32,
    pub(crate) width: i32,
    pub(crate) height: i32,
    pub(crate) attention: bool,
    pub(crate) thread: Option<String>,
    pub(crate) minimized: bool,
}

impl ContextWindowSnapshot {
    pub(crate) fn same_v1(&self, other: &Self) -> bool {
        self.app_id == other.app_id
            && self.title == other.title
            && self.workspace == other.workspace
            && self.display == other.display
            && self.mode == other.mode
            && self.x == other.x
            && self.y == other.y
            && self.width == other.width
            && self.height == other.height
            && self.attention == other.attention
            && self.thread == other.thread
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContextSnapshot {
    pub(crate) state: ContextStateSnapshot,
    pub(crate) visiting: Option<String>,
    pub(crate) displays: BTreeMap<String, ContextDisplaySnapshot>,
    pub(crate) windows: BTreeMap<String, ContextWindowSnapshot>,
}

#[derive(Default)]
pub(crate) struct AgentOpsState {
    /// Bound `crowbar_agent_context_v1` watchers -> last snapshot sent.
    context_watchers: HashMap<(ClientId, u32), ContextSnapshot>,
    /// Bound `crowbar_agent_ops_v1` watchers -> thread ID of their socket.
    ops_watchers: HashMap<(ClientId, u32), String>,
    /// Which `(client, ops_obj, window_surface)` pairs currently have an
    /// active `hold(window_id, 1)` reported, so `hold(window_id, 0)` is sent
    /// once when the hold ends or the window closes.
    reported_holds: HashSet<(ClientId, u32, SurfaceId)>,
    /// Single earliest-deadline timer for expiring human step-in holds.
    hold_timer: Option<TimerId>,
}

impl AgentOpsState {
    /// A context object is told `told`, the latest it was sent.
    pub(crate) fn context_told(&mut self, watcher: (ClientId, u32), told: ContextSnapshot) {
        self.context_watchers.insert(watcher, told);
    }

    /// What a context object was last sent.
    pub(crate) fn last_context(&self, watcher: (ClientId, u32)) -> Option<&ContextSnapshot> {
        self.context_watchers.get(&watcher)
    }

    /// A context object is watched no more. Returns what it was last sent.
    pub(crate) fn forget_context(&mut self, watcher: (ClientId, u32)) -> Option<ContextSnapshot> {
        self.context_watchers.remove(&watcher)
    }

    pub(crate) fn has_context_watchers(&self) -> bool {
        !self.context_watchers.is_empty()
    }

    pub(crate) fn context_watchers(&self) -> Vec<(ClientId, u32)> {
        self.context_watchers.keys().copied().collect()
    }

    /// How many context objects a client has bound.
    pub(crate) fn context_watchers_of(&self, client_id: ClientId) -> usize {
        self.context_watchers
            .keys()
            .filter(|(cid, _)| *cid == client_id)
            .count()
    }

    /// An ops object is bound, for `thread`.
    pub(crate) fn watch_ops(&mut self, watcher: (ClientId, u32), thread: String) {
        self.ops_watchers.insert(watcher, thread);
    }

    /// An ops object is gone, and the holds it was told of with it.
    pub(crate) fn forget_ops(&mut self, (client_id, object_id): (ClientId, u32)) {
        self.ops_watchers.remove(&(client_id, object_id));
        self.reported_holds
            .retain(|&(cid, oid, _)| !(cid == client_id && oid == object_id));
    }

    pub(crate) fn has_ops_watchers(&self) -> bool {
        !self.ops_watchers.is_empty()
    }

    pub(crate) fn watches_ops(&self, watcher: (ClientId, u32)) -> bool {
        self.ops_watchers.contains_key(&watcher)
    }

    pub(crate) fn ops_watchers(&self) -> Vec<(ClientId, u32)> {
        self.ops_watchers.keys().copied().collect()
    }

    /// Every bound ops object, with its thread.
    pub(crate) fn ops_watchers_with_threads(&self) -> Vec<(ClientId, u32, String)> {
        self.ops_watchers
            .iter()
            .map(|(&(cid, oid), t)| (cid, oid, t.clone()))
            .collect()
    }

    /// The ops objects bound for `thread`.
    pub(crate) fn ops_watchers_for(&self, thread: &str) -> Vec<(ClientId, u32)> {
        self.ops_watchers
            .iter()
            .filter(|(_, t)| t.as_str() == thread)
            .map(|(&key, _)| key)
            .collect()
    }

    /// How many ops objects a client has bound.
    pub(crate) fn ops_watchers_of(&self, client_id: ClientId) -> usize {
        self.ops_watchers.keys().filter(|(cid, _)| *cid == client_id).count()
    }

    /// Whether no ops object is bound and no hold is reported: there is
    /// nobody to tell of a hold, and none to end.
    pub(crate) fn nobody_hears_holds(&self) -> bool {
        self.ops_watchers.is_empty() && self.reported_holds.is_empty()
    }

    /// The holds reported that are not among `desired`.
    pub(crate) fn holds_ended(&self, desired: &HashSet<(ClientId, u32, SurfaceId)>) -> Vec<(ClientId, u32, SurfaceId)> {
        self.reported_holds.difference(desired).copied().collect()
    }

    /// The holds among `desired` that are not reported.
    pub(crate) fn holds_started(
        &self,
        desired: &HashSet<(ClientId, u32, SurfaceId)>,
    ) -> Vec<(ClientId, u32, SurfaceId)> {
        desired.difference(&self.reported_holds).copied().collect()
    }

    pub(crate) fn hold_reported(&mut self, hold: (ClientId, u32, SurfaceId)) {
        self.reported_holds.insert(hold);
    }

    pub(crate) fn hold_over(&mut self, hold: (ClientId, u32, SurfaceId)) {
        self.reported_holds.remove(&hold);
    }

    pub(crate) fn has_hold_timer(&self) -> bool {
        self.hold_timer.is_some()
    }

    /// The hold timer, which is set no more.
    pub(crate) fn take_hold_timer(&mut self) -> Option<TimerId> {
        self.hold_timer.take()
    }

    pub(crate) fn set_hold_timer(&mut self, timer: TimerId) {
        self.hold_timer = Some(timer);
    }

    /// A client is gone: what was kept for its context and ops objects is
    /// let go.
    pub(crate) fn forget_client(&mut self, client_id: ClientId) {
        self.context_watchers.retain(|&(cid, _), _| cid != client_id);
        self.ops_watchers.retain(|&(cid, _), _| cid != client_id);
        self.reported_holds.retain(|&(cid, _, _)| cid != client_id);
    }
}
