//! Wayland ops, desktop context, descriptor clipboard reads, and thread events
//! for the Agent (`crowbar_agent_v1`, ADR 0047).
//!
//! - `crowbar_agent_context_v1` is offered on Lever's own Wayland connection
//!   and on each thread's Wayland socket: it delivers the initial desktop
//!   context snapshot on bind and incremental change batches thereafter,
//!   without ever carrying window contents.
//! - `crowbar_agent_ops_v1` is offered on a thread's Wayland socket alone:
//!   every input op (`pointer_move`, `pointer_button`, `click`, `drag`,
//!   `scroll`, `key`, `text`, `wait`) and clipboard/selection read is
//!   implicitly scoped to that thread, holds every rule around the Agent's
//!   pointer and shares, passes raw clipboard/selection bytes via OS pipe
//!   descriptors with zero image decoding in Fulcrum, and pushes thread-scoped
//!   `share_take`, `hold`, and `stop` events.

use std::collections::{BTreeMap, HashMap, HashSet};

use fulcrum_wire::protocol::crowbar_agent_v1::{crowbar_agent_op_v1, crowbar_agent_ops_v1};

use crate::{
    event_loop::TimerId,
    model::ids::{ClientId, SurfaceId},
};

pub(crate) const AGENT_CONTEXT_VERSION: u32 = 1;
pub(crate) const AGENT_OPS_VERSION: u32 = 2;

/// Backpressure ceiling for spontaneous `crowbar_agent_context_v1` pushes.
/// Well below `fulcrum_wire::MAX_BYTES_OUT` (1 MiB) so a momentarily busy
/// client (such as Lever blocking in a paced op) cannot be disconnected and
/// lose its active Shares and Allowances from unread title/geometry bursts.
const CONTEXT_BACKPRESSURE_BYTES: usize = 64 * 1024;

const MAX_CONTEXT_LABEL_BYTES: usize = 1024;
const MAX_SHARE_TOKEN_BYTES: usize = 128;
pub(crate) const MAX_PENDING_WAYLAND_OPS_PER_CLIENT: usize = 16;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

const TEXT_MIMES: [&str; 3] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain"];
const PNG_MIME: &str = "image/png";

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
struct ContextStateSnapshot {
    workspace: u32,
    active_window: Option<String>,
    locked: bool,
    pointer_display: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ContextDisplaySnapshot {
    width: i32,
    height: i32,
    x: i32,
    y: i32,
    scale: u32,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ContextWindowSnapshot {
    app_id: String,
    title: String,
    workspace: u32,
    display: Option<String>,
    mode: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    attention: bool,
    thread: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ContextSnapshot {
    state: ContextStateSnapshot,
    displays: BTreeMap<String, ContextDisplaySnapshot>,
    windows: BTreeMap<String, ContextWindowSnapshot>,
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

fn cap_utf8(s: &str, max_bytes: usize) -> String {
    if s.len() <= max_bytes {
        return s.to_string();
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s[..end].to_string()
}

pub(crate) fn op_reason_code(code: &str) -> u32 {
    use crowbar_agent_op_v1::reason;
    match code {
        "not_shared" => reason::NOT_SHARED,
        "stepped_in" => reason::STEPPED_IN,
        "in_use" => reason::IN_USE,
        "locked" => reason::LOCKED,
        "stopped" => reason::STOPPED,
        "not_found" => reason::NOT_FOUND,
        "not_visible" => reason::NOT_VISIBLE,
        "invalid_request" => reason::INVALID_REQUEST,
        "busy" => reason::BUSY,
        _ => reason::UNAVAILABLE,
    }
}

fn protocol_button_to_evdev(button: u32) -> Result<u32, &'static str> {
    match button {
        crowbar_agent_ops_v1::button::LEFT => Ok(BTN_LEFT),
        crowbar_agent_ops_v1::button::RIGHT => Ok(BTN_RIGHT),
        crowbar_agent_ops_v1::button::MIDDLE => Ok(BTN_MIDDLE),
        _ => Err("button must be left (0), right (1), or middle (2)"),
    }
}

mod clipboard;
mod context;
mod ops;
