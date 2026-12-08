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
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ContextSnapshot {
    pub(crate) state: ContextStateSnapshot,
    pub(crate) displays: BTreeMap<String, ContextDisplaySnapshot>,
    pub(crate) windows: BTreeMap<String, ContextWindowSnapshot>,
}

#[derive(Default)]
pub(crate) struct AgentOpsState {
    /// Bound `crowbar_agent_context_v1` watchers -> last snapshot sent.
    pub(crate) context_watchers: HashMap<(ClientId, u32), ContextSnapshot>,
    /// Bound `crowbar_agent_ops_v1` watchers -> thread ID of their socket.
    pub(crate) ops_watchers: HashMap<(ClientId, u32), String>,
    /// Which `(client, ops_obj, window_surface)` pairs currently have an
    /// active `hold(window_id, 1)` reported, so `hold(window_id, 0)` is sent
    /// once when the hold ends or the window closes.
    pub(crate) reported_holds: HashSet<(ClientId, u32, SurfaceId)>,
    /// Single earliest-deadline timer for expiring human step-in holds.
    pub(crate) hold_timer: Option<TimerId>,
}
