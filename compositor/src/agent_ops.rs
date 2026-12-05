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

use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap, HashSet},
    os::fd::OwnedFd,
    time::Instant,
};

use fulcrum_wire::protocol::{
    crowbar_agent_v1::{
        crowbar_agent_clipboard_read_v1, crowbar_agent_context_v1, crowbar_agent_op_v1, crowbar_agent_ops_v1,
    },
    primary_selection_unstable_v1::zwp_primary_selection_source_v1,
    wayland::wl_data_source,
};
use rustix::pipe::{PipeFlags, pipe_with};

use crate::{
    State,
    client::{ClientId, ObjectKind, ProtocolError},
    control::window_id,
    event_loop::{TimerId, TimerKey},
    identity::Identity,
    modes::Mode,
    shares::UseAuthorization,
    surface::SurfaceId,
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

impl State {
    fn current_context_snapshot(&self) -> ContextSnapshot {
        let active_window = self.window_for_desktop_context().map(window_id);
        let (px, py) = (self.pointer.0.floor() as i32, self.pointer.1.floor() as i32);
        let pointer_display = self
            .outputs
            .iter()
            .find(|output| output.rect().contains(px, py))
            .map(|output| cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES));

        let mut displays = BTreeMap::new();
        for output in &self.outputs {
            displays.insert(
                cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES),
                ContextDisplaySnapshot {
                    width: output.size.0,
                    height: output.size.1,
                    x: output.position.0,
                    y: output.position.1,
                    scale: output.scale_120,
                },
            );
        }

        let mut windows = BTreeMap::new();
        for window in &self.windows {
            if self.is_agent_window(window.surface) {
                continue;
            }
            let requests = self.xdg.get(&window.surface).map(|xdg| &xdg.toplevel);
            let display = self
                .display_of_window(window.surface)
                .and_then(|number| self.outputs.iter().find(|output| output.number == number))
                .map(|output| cap_utf8(&output.name, MAX_CONTEXT_LABEL_BYTES));
            let mode = match window.mode {
                Mode::Floating => crowbar_agent_context_v1::window_mode::FLOATING,
                Mode::Maximized => crowbar_agent_context_v1::window_mode::MAXIMIZED,
                Mode::Fullscreen => crowbar_agent_context_v1::window_mode::FULLSCREEN,
                Mode::Left | Mode::Right => crowbar_agent_context_v1::window_mode::TILED,
            };
            let rect = self.window_rect(window);
            windows.insert(
                window_id(window.surface),
                ContextWindowSnapshot {
                    app_id: cap_utf8(requests.map_or("", |r| r.app_id.as_str()), MAX_CONTEXT_LABEL_BYTES),
                    title: cap_utf8(requests.map_or("", |r| r.title.as_str()), MAX_CONTEXT_LABEL_BYTES),
                    workspace: crate::agent_workspaces::wire_workspace(window.workspace),
                    display,
                    mode,
                    x: rect.x,
                    y: rect.y,
                    width: rect.width,
                    height: rect.height,
                    attention: window.attention,
                    thread: window
                        .thread
                        .as_deref()
                        .map(|thread| cap_utf8(thread, MAX_CONTEXT_LABEL_BYTES)),
                },
            );
        }

        ContextSnapshot {
            state: ContextStateSnapshot {
                workspace: self.workspace,
                active_window,
                locked: self.locked(),
                pointer_display,
            },
            displays,
            windows,
        }
    }

    fn emit_full_context(&mut self, client_id: ClientId, object_id: u32, snap: &ContextSnapshot) {
        let Some(client) = self.clients.get_mut(&client_id) else {
            return;
        };
        client.send(
            object_id,
            crowbar_agent_context_v1::Event::State {
                workspace: snap.state.workspace,
                active_window: snap.state.active_window.clone(),
                locked: u32::from(snap.state.locked),
                pointer_display: snap.state.pointer_display.clone(),
            },
        );
        for (name, d) in &snap.displays {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Display {
                    name: name.clone(),
                    width: d.width,
                    height: d.height,
                    x: d.x,
                    y: d.y,
                    scale: d.scale,
                },
            );
        }
        for (id, w) in &snap.windows {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Window {
                    id: id.clone(),
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    workspace: w.workspace,
                    display: w.display.clone(),
                    mode: w.mode,
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                    attention: u32::from(w.attention),
                    thread: w.thread.clone(),
                },
            );
        }
        client.send(object_id, crowbar_agent_context_v1::Event::Done);
    }

    fn emit_context_diff(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        prev: &ContextSnapshot,
        curr: &ContextSnapshot,
        force_done: bool,
    ) -> bool {
        let state_changed = prev.state != curr.state;
        let removed_displays: Vec<&String> = prev
            .displays
            .keys()
            .filter(|name| !curr.displays.contains_key(*name))
            .collect();
        let changed_displays: Vec<(&String, &ContextDisplaySnapshot)> = curr
            .displays
            .iter()
            .filter(|(name, d)| prev.displays.get(*name) != Some(*d))
            .collect();
        let removed_windows: Vec<&String> = prev
            .windows
            .keys()
            .filter(|id| !curr.windows.contains_key(*id))
            .collect();
        let changed_windows: Vec<(&String, &ContextWindowSnapshot)> = curr
            .windows
            .iter()
            .filter(|(id, w)| prev.windows.get(*id) != Some(*w))
            .collect();

        let any_change = state_changed
            || !removed_displays.is_empty()
            || !changed_displays.is_empty()
            || !removed_windows.is_empty()
            || !changed_windows.is_empty();

        if !any_change && !force_done {
            return false;
        }
        let Some(client) = self.clients.get_mut(&client_id) else {
            return false;
        };
        if state_changed {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::State {
                    workspace: curr.state.workspace,
                    active_window: curr.state.active_window.clone(),
                    locked: u32::from(curr.state.locked),
                    pointer_display: curr.state.pointer_display.clone(),
                },
            );
        }
        for name in removed_displays {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::DisplayRemoved { name: name.clone() },
            );
        }
        for (name, d) in changed_displays {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Display {
                    name: name.clone(),
                    width: d.width,
                    height: d.height,
                    x: d.x,
                    y: d.y,
                    scale: d.scale,
                },
            );
        }
        for id in removed_windows {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::WindowClosed { id: id.clone() },
            );
        }
        for (id, w) in changed_windows {
            client.send(
                object_id,
                crowbar_agent_context_v1::Event::Window {
                    id: id.clone(),
                    app_id: w.app_id.clone(),
                    title: w.title.clone(),
                    workspace: w.workspace,
                    display: w.display.clone(),
                    mode: w.mode,
                    x: w.x,
                    y: w.y,
                    width: w.width,
                    height: w.height,
                    attention: u32::from(w.attention),
                    thread: w.thread.clone(),
                },
            );
        }
        client.send(object_id, crowbar_agent_context_v1::Event::Done);
        any_change
    }

    /// Called when a client binds `crowbar_agent_context_v1`.
    pub(crate) fn agent_context_bound(&mut self, client_id: ClientId, object_id: u32) {
        let snap = self.current_context_snapshot();
        self.emit_full_context(client_id, object_id, &snap);
        self.agent_ops.context_watchers.insert((client_id, object_id), snap);
    }

    /// Handles requests on `crowbar_agent_context_v1`.
    pub(crate) fn agent_context_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_context_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            crowbar_agent_context_v1::Request::Refresh => {
                let curr = self.current_context_snapshot();
                if let Some(prev) = self.agent_ops.context_watchers.get(&(client_id, object_id)).cloned() {
                    self.emit_context_diff(client_id, object_id, &prev, &curr, true);
                } else {
                    self.emit_full_context(client_id, object_id, &curr);
                }
                self.agent_ops.context_watchers.insert((client_id, object_id), curr);
                Ok(())
            }
            crowbar_agent_context_v1::Request::Destroy => {
                self.agent_ops.context_watchers.remove(&(client_id, object_id));
                Ok(())
            }
        }
    }

    /// Called once per event-loop turn to push incremental desktop context
    /// updates and reconcile human-hold expiration events for bound Agent
    /// watchers.
    pub(crate) fn tell_agent_of_changes(&mut self) {
        self.reconcile_agent_hold_events();
        if self.agent_ops.context_watchers.is_empty() {
            return;
        }
        let curr = self.current_context_snapshot();
        let watchers: Vec<(ClientId, u32)> = self.agent_ops.context_watchers.keys().copied().collect();
        for key @ (client_id, object_id) in watchers {
            let Some(client) = self.clients.get(&client_id) else {
                continue;
            };
            if client.doomed || client.conn.waiting() >= CONTEXT_BACKPRESSURE_BYTES {
                // Leave `prev` unchanged so the next diff (or an explicit
                // `refresh`) reconciles every missed change without overflowing
                // the client's outbound buffer.
                continue;
            }
            if self.agent_ops.context_watchers.get(&key) == Some(&curr) {
                continue;
            }
            let Some(prev) = self.agent_ops.context_watchers.remove(&key) else {
                continue;
            };
            self.emit_context_diff(client_id, object_id, &prev, &curr, false);
            self.agent_ops.context_watchers.insert(key, curr.clone());
        }
    }

    /// Resolves the thread ID for a client connected on a thread's Wayland socket.
    pub(crate) fn thread_id_for_client(&self, client_id: ClientId) -> Option<String> {
        let client = self.clients.get(&client_id)?;
        let Identity::Thread(sock_id) = client.identity else {
            return None;
        };
        self.thread_id_for_socket(sock_id).map(str::to_string)
    }

    /// Called when a client binds `crowbar_agent_ops_v1`.
    pub(crate) fn agent_ops_bound(&mut self, client_id: ClientId, object_id: u32) {
        let Some(thread) = self.thread_id_for_client(client_id) else {
            return;
        };
        self.agent_ops
            .ops_watchers
            .insert((client_id, object_id), thread.clone());
        if self.agent_input.global_stop
            && let Some(client) = self.clients.get_mut(&client_id)
        {
            client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active: 1 });
        }
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Emits `crowbar_agent_ops_v1.share_take` to every bound ops object on
    /// `thread`'s socket.
    pub(crate) fn notify_thread_share_take(&mut self, thread: &str, kind: &str, target: Option<&str>) {
        let targets: Vec<(ClientId, u32)> = self
            .agent_ops
            .ops_watchers
            .iter()
            .filter(|(_, t)| t.as_str() == thread)
            .map(|(&key, _)| key)
            .collect();
        for (client_id, object_id) in targets {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::ShareTake {
                        kind: kind.to_string(),
                        target: target.map(str::to_string),
                    },
                );
            }
        }
    }

    /// Emits `crowbar_agent_ops_v1.stop(active)` to every bound ops object.
    pub(crate) fn notify_agent_stop(&mut self, active: bool) {
        let targets: Vec<(ClientId, u32)> = self.agent_ops.ops_watchers.keys().copied().collect();
        let active = u32::from(active);
        for (client_id, object_id) in targets {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(object_id, crowbar_agent_ops_v1::Event::Stop { active });
            }
        }
    }

    /// Whether the single human-hold expiration timer is currently armed.
    pub fn has_human_hold_timer(&self) -> bool {
        self.agent_ops.hold_timer.is_some()
    }

    pub(crate) fn agent_context_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops
            .context_watchers
            .keys()
            .filter(|(cid, _)| *cid == client_id)
            .count()
    }

    pub(crate) fn agent_ops_watcher_count(&self, client_id: ClientId) -> usize {
        self.agent_ops
            .ops_watchers
            .keys()
            .filter(|(cid, _)| *cid == client_id)
            .count()
    }

    /// Schedules the single earliest human-hold expiration timer so bound
    /// clients receive `hold(window_id, 0)` promptly even on an idle desktop.
    pub(crate) fn schedule_human_hold_timer(&mut self) {
        if let Some(timer) = self.agent_ops.hold_timer.take() {
            self.event_loop.cancel_timer(timer);
        }
        if self.agent_ops.ops_watchers.is_empty() && self.agent_ops.reported_holds.is_empty() {
            return;
        }
        if let Some(earliest) = self.agent_input.next_human_hold_expiry() {
            let timer = self.event_loop.set_timer(earliest, TimerKey::HumanHoldCheck);
            self.agent_ops.hold_timer = Some(timer);
        }
    }

    /// Event-loop timer callback when the earliest human hold deadline arrives.
    pub(crate) fn human_hold_timer_expired(&mut self) {
        self.agent_ops.hold_timer = None;
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Synchronizes `crowbar_agent_ops_v1.hold(window_id, 1|0)` with currently
    /// active human step-in holds on windows concerning each bound thread.
    pub(crate) fn reconcile_agent_hold_events(&mut self) {
        if self.agent_ops.ops_watchers.is_empty() && self.agent_ops.reported_holds.is_empty() {
            return;
        }
        let now = Instant::now();
        // Prune expired holds (while keeping holds backed by a currently pressed key/button).
        let held_pkeys: HashSet<crate::agent_input::ProcessKey> = self.agent_input.active_human_hold_keys(now);

        let mut desired: HashSet<(ClientId, u32, SurfaceId)> = HashSet::new();
        if !held_pkeys.is_empty() && !self.agent_ops.ops_watchers.is_empty() {
            let held_windows: Vec<SurfaceId> = self
                .windows
                .iter()
                .filter(|w| {
                    !self.is_agent_window(w.surface)
                        && self
                            .app_surface_process_key(w.surface)
                            .is_some_and(|pk| held_pkeys.contains(&pk))
                })
                .map(|w| w.surface)
                .collect();
            let watchers: Vec<(ClientId, u32, String)> = self
                .agent_ops
                .ops_watchers
                .iter()
                .map(|(&(cid, oid), t)| (cid, oid, t.clone()))
                .collect();
            for (client_id, object_id, thread) in watchers {
                for &surface in &held_windows {
                    let owned =
                        self.agent_input.window_owner.get(&surface).map(String::as_str) == Some(thread.as_str());
                    let authorized = !matches!(self.authorize_window_use(&thread, surface), UseAuthorization::Denied);
                    if owned || authorized {
                        desired.insert((client_id, object_id, surface));
                    }
                }
            }
        }

        let ended: Vec<(ClientId, u32, SurfaceId)> =
            self.agent_ops.reported_holds.difference(&desired).copied().collect();
        for key @ (client_id, object_id, surface) in ended {
            self.agent_ops.reported_holds.remove(&key);
            if self.agent_ops.ops_watchers.contains_key(&(client_id, object_id))
                && let Some(client) = self.clients.get_mut(&client_id)
            {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 0,
                    },
                );
            }
        }

        let started: Vec<(ClientId, u32, SurfaceId)> =
            desired.difference(&self.agent_ops.reported_holds).copied().collect();
        let any_started = !started.is_empty();
        for key @ (client_id, object_id, surface) in started {
            self.agent_ops.reported_holds.insert(key);
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    object_id,
                    crowbar_agent_ops_v1::Event::Hold {
                        window_id: window_id(surface),
                        active: 1,
                    },
                );
            }
        }
        if any_started && self.agent_ops.hold_timer.is_none() {
            self.schedule_human_hold_timer();
        }
    }

    /// Sends the final `done` or `refused` result for an Agent input/wait op.
    pub(crate) fn finish_agent_op(&mut self, target: AgentOpReplyTarget, result: Result<bool, (&str, &str)>) {
        match target {
            AgentOpReplyTarget::Virtual { queue } => self.virtual_op_finished(queue, result.is_ok()),
            AgentOpReplyTarget::Wayland { client_id, object_id } => {
                let Some(client) = self.clients.get_mut(&client_id) else {
                    return;
                };
                if !client.objects.contains_key(&object_id) {
                    return;
                }
                match result {
                    Ok(drawn) => {
                        client.send(
                            object_id,
                            crowbar_agent_op_v1::Event::Done {
                                drawn: u32::from(drawn),
                            },
                        );
                    }
                    Err((code, msg)) => {
                        client.send(
                            object_id,
                            crowbar_agent_op_v1::Event::Refused {
                                reason: op_reason_code(code),
                                message: msg.to_string(),
                            },
                        );
                    }
                }
            }
        }
    }

    fn count_pending_wayland_ops_for_client(&self, client_id: ClientId) -> usize {
        let paced = self
            .agent_input
            .pending_paced
            .values()
            .filter(
                |p| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id),
            )
            .count();
        let waits = self
            .agent_input
            .pending_waits
            .values()
            .filter(|p| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .count();
        paced + waits
    }

    fn create_agent_op_object(
        &mut self,
        client_id: ClientId,
        ops_object: u32,
        id: fulcrum_wire::NewId,
    ) -> Result<AgentOpReplyTarget, ProtocolError> {
        let version = self
            .clients
            .get(&client_id)
            .and_then(|c| c.objects.get(&ops_object))
            .map_or(1, |o| o.version);
        if let Some(client) = self.clients.get_mut(&client_id) {
            client.create(
                id,
                Cow::Borrowed(crowbar_agent_op_v1::NAME),
                Some(&crowbar_agent_op_v1::INFO),
                version,
                ObjectKind::AgentOp,
            )?;
        }
        Ok(AgentOpReplyTarget::Wayland {
            client_id,
            object_id: id.0,
        })
    }

    fn check_wayland_op_budget(&mut self, target: AgentOpReplyTarget, thread: &str, is_wait: bool) -> bool {
        let AgentOpReplyTarget::Wayland { client_id, .. } = target else {
            return true;
        };
        if self.count_pending_wayland_ops_for_client(client_id) >= MAX_PENDING_WAYLAND_OPS_PER_CLIENT {
            self.finish_agent_op(target, Err(("busy", "too many pending Agent ops on this client")));
            return false;
        }
        if !is_wait
            && self
                .agent_input
                .pending_paced
                .values()
                .any(|p| p.target.thread == thread)
        {
            self.finish_agent_op(
                target,
                Err(("busy", "another paced input op is already in flight for this thread")),
            );
            return false;
        }
        true
    }

    /// Handles requests on `crowbar_agent_ops_v1`.
    pub(crate) fn agent_ops_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_ops_v1::Request,
    ) -> Result<(), ProtocolError> {
        let thread = self.thread_id_for_client(client_id);
        match request {
            crowbar_agent_ops_v1::Request::Destroy => {
                self.agent_ops.ops_watchers.remove(&(client_id, object_id));
                self.agent_ops
                    .reported_holds
                    .retain(|&(cid, oid, _)| !(cid == client_id && oid == object_id));
            }
            crowbar_agent_ops_v1::Request::PointerMove {
                id,
                window_id,
                x,
                y,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) =
                    self.agent_input_pointer_move_op(target, &thread, &window_id, x, y, u64::from(wait_ms))
                {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::PointerButton {
                id,
                window_id,
                button,
                state,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                let evdev_button = match protocol_button_to_evdev(button) {
                    Ok(b) => b,
                    Err(msg) => {
                        self.finish_agent_op(target, Err(("invalid_request", msg)));
                        return Ok(());
                    }
                };
                let pressed = match state {
                    crowbar_agent_ops_v1::button_state::RELEASED => false,
                    crowbar_agent_ops_v1::button_state::PRESSED => true,
                    _ => {
                        self.finish_agent_op(
                            target,
                            Err(("invalid_request", "state must be released (0) or pressed (1)")),
                        );
                        return Ok(());
                    }
                };
                if let Some(res) = self.agent_input_pointer_button_op(
                    target,
                    &thread,
                    &window_id,
                    evdev_button,
                    pressed,
                    u64::from(wait_ms),
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Click {
                id,
                window_id,
                x,
                y,
                button,
                count,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                let evdev_button = match protocol_button_to_evdev(button) {
                    Ok(b) => b,
                    Err(msg) => {
                        self.finish_agent_op(target, Err(("invalid_request", msg)));
                        return Ok(());
                    }
                };
                if let Some(res) = self.agent_input_click_op(
                    target,
                    &thread,
                    &window_id,
                    (x, y),
                    evdev_button,
                    count,
                    u64::from(wait_ms),
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Drag {
                id,
                window_id,
                from_x,
                from_y,
                to_x,
                to_y,
                button,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                let evdev_button = match protocol_button_to_evdev(button) {
                    Ok(b) => b,
                    Err(msg) => {
                        self.finish_agent_op(target, Err(("invalid_request", msg)));
                        return Ok(());
                    }
                };
                if let Some(res) = self.agent_input_drag_op(
                    target,
                    &thread,
                    &window_id,
                    (from_x, from_y),
                    (to_x, to_y),
                    evdev_button,
                    u64::from(wait_ms),
                ) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Scroll {
                id,
                window_id,
                x,
                y,
                dx,
                dy,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) =
                    self.agent_input_scroll_op(target, &thread, &window_id, (x, y), dx, dy, u64::from(wait_ms))
                {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Key {
                id,
                window_id,
                key,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_key_op(target, &thread, &window_id, &key, u64::from(wait_ms)) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Text {
                id,
                window_id,
                text,
                wait_ms,
            } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, false) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_text_op(target, &thread, &window_id, &text, u64::from(wait_ms)) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::Wait { id, window_id, wait_ms } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if !self.check_wayland_op_budget(target, &thread, true) {
                    return Ok(());
                }
                if let Some(res) = self.agent_input_wait_op(target, &thread, &window_id, u64::from(wait_ms)) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::ReadClipboard {
                id,
                kind,
                source,
                token,
            } => {
                let (version, active_reads) = self
                    .clients
                    .get(&client_id)
                    .map(|c| {
                        let ver = c.objects.get(&object_id).map_or(1, |o| o.version);
                        let reads = c
                            .objects
                            .values()
                            .filter(|o| matches!(o.kind, ObjectKind::AgentClipboardRead))
                            .count();
                        (ver, reads)
                    })
                    .unwrap_or((1, 0));
                if let Some(client) = self.clients.get_mut(&client_id) {
                    client.create(
                        id,
                        Cow::Borrowed(crowbar_agent_clipboard_read_v1::NAME),
                        Some(&crowbar_agent_clipboard_read_v1::INFO),
                        version,
                        ObjectKind::AgentClipboardRead,
                    )?;
                }
                if active_reads >= crate::limits::CLIENT_AGENT_CLIPBOARD_READS {
                    self.send_clipboard_refused(
                        client_id,
                        id.0,
                        crowbar_agent_clipboard_read_v1::reason::BUSY,
                        "too many active clipboard reads",
                    );
                    return Ok(());
                }
                self.handle_wayland_read_clipboard(client_id, id.0, thread, kind, source, token);
            }
            crowbar_agent_ops_v1::Request::GiveKeyboard { id, window_id } => {
                let target = self.create_agent_op_object(client_id, object_id, id)?;
                let Some(thread) = thread else {
                    self.finish_agent_op(target, Err(("unavailable", "thread socket is closed")));
                    return Ok(());
                };
                if let Some(res) = self.agent_input_give_keyboard_op(&thread, &window_id) {
                    self.finish_agent_op(target, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
            crowbar_agent_ops_v1::Request::ReadTree { id, window_id } => {
                let version = self
                    .clients
                    .get(&client_id)
                    .and_then(|c| c.objects.get(&object_id))
                    .map_or(1, |o| o.version);
                self.read_tree(client_id, id, version, thread, &window_id)?;
            }
        }
        Ok(())
    }

    /// Handles requests on `crowbar_agent_op_v1` (cancels any in-flight op on `destroy`).
    pub(crate) fn agent_op_request(
        &mut self,
        client_id: ClientId,
        object_id: u32,
        request: crowbar_agent_op_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            crowbar_agent_op_v1::Request::Destroy => {
                self.cancel_wayland_op(client_id, object_id);
                Ok(())
            }
        }
    }

    /// Handles requests on `crowbar_agent_clipboard_read_v1`.
    pub(crate) fn agent_clipboard_read_request(
        &mut self,
        request: crowbar_agent_clipboard_read_v1::Request,
    ) -> Result<(), ProtocolError> {
        match request {
            crowbar_agent_clipboard_read_v1::Request::Destroy => Ok(()),
        }
    }

    /// Cleans up all `crowbar_agent_context_v1`, `crowbar_agent_ops_v1`, and
    /// in-flight `crowbar_agent_op_v1` state owned by `client_id` on disconnect.
    pub(crate) fn forget_client_agent_ops(&mut self, client_id: ClientId) {
        self.agent_ops.context_watchers.retain(|&(cid, _), _| cid != client_id);
        self.agent_ops.ops_watchers.retain(|&(cid, _), _| cid != client_id);
        self.agent_ops.reported_holds.retain(|&(cid, _, _)| cid != client_id);
        self.cancel_wayland_ops_for_client(client_id);
    }

    fn send_clipboard_refused(&mut self, client_id: ClientId, object_id: u32, reason: u32, message: &str) {
        if let Some(client) = self.clients.get_mut(&client_id)
            && client.objects.contains_key(&object_id)
        {
            client.send(
                object_id,
                crowbar_agent_clipboard_read_v1::Event::Refused {
                    reason,
                    message: message.to_string(),
                },
            );
        }
    }

    fn resolve_clipboard_target(
        &self,
        source_id: Option<crate::data_device::SourceId>,
    ) -> Option<(ClientId, u32, String)> {
        let source = source_id.and_then(|id| self.data.sources.get(&id))?;
        let client = self.clients.get(&source.client)?;
        if client.doomed {
            return None;
        }
        let mime = if let Some(text_mime) = TEXT_MIMES
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))
        {
            text_mime.to_string()
        } else if source.mime_types.iter().any(|m| m == PNG_MIME) {
            PNG_MIME.to_string()
        } else {
            return None;
        };
        Some((source.client, source.object, mime))
    }

    fn resolve_primary_selection_target(
        &self,
        primary_id: Option<crate::primary_selection::PrimarySourceId>,
    ) -> Option<(ClientId, u32, String)> {
        let source = primary_id.and_then(|id| self.primary.sources.get(&id))?;
        let client = self.clients.get(&source.client)?;
        if client.doomed {
            return None;
        }
        let mime = TEXT_MIMES
            .into_iter()
            .find(|mime| source.mime_types.iter().any(|m| m == mime))?;
        Some((source.client, source.object, mime.to_string()))
    }

    fn handle_wayland_read_clipboard(
        &mut self,
        client_id: ClientId,
        read_obj: u32,
        thread: Option<String>,
        kind: u32,
        source: u32,
        token: Option<String>,
    ) {
        use crowbar_agent_clipboard_read_v1::{Event as ReadEvent, reason};
        use crowbar_agent_ops_v1::{clipboard_kind, clipboard_source};

        let Some(thread) = thread else {
            self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, "thread socket is closed");
            return;
        };
        let want_clip = match kind {
            clipboard_kind::CLIPBOARD => (true, false),
            clipboard_kind::PRIMARY_SELECTION => (false, true),
            clipboard_kind::CLIPBOARD_AND_SELECTION => (true, true),
            _ => {
                self.send_clipboard_refused(client_id, read_obj, reason::INVALID_REQUEST, "invalid clipboard kind");
                return;
            }
        };
        let is_person = match source {
            clipboard_source::PERSON => true,
            clipboard_source::AGENT => false,
            _ => {
                self.send_clipboard_refused(
                    client_id,
                    read_obj,
                    reason::INVALID_REQUEST,
                    "source must be person (0) or agent (1)",
                );
                return;
            }
        };
        if let Some(ref tok) = token
            && (tok.is_empty() || tok.len() > MAX_SHARE_TOKEN_BYTES)
        {
            self.send_clipboard_refused(
                client_id,
                read_obj,
                reason::INVALID_REQUEST,
                "token must be a non-empty string",
            );
            return;
        }
        if self.locked() {
            self.send_clipboard_refused(client_id, read_obj, reason::LOCKED, "the desktop is locked");
            return;
        }
        if is_person
            && !self
                .shares
                .is_authorized_clipboard(self.shares.agent_session, &thread, token.as_deref())
        {
            let msg = if want_clip.0 {
                "clipboard is not shared with this thread"
            } else {
                "primary selection is not shared with this thread"
            };
            self.send_clipboard_refused(client_id, read_obj, reason::NOT_SHARED, msg);
            return;
        }

        let clip_source_id = if is_person {
            self.data.selection
        } else {
            self.agent_input.threads.get(&thread).and_then(|t| t.clipboard)
        };
        let prim_source_id = if is_person {
            self.primary.selection
        } else {
            self.agent_input.threads.get(&thread).and_then(|t| t.primary)
        };

        let clip_target = if want_clip.0 {
            self.resolve_clipboard_target(clip_source_id)
        } else {
            None
        };
        let sel_target = if want_clip.1 {
            self.resolve_primary_selection_target(prim_source_id)
        } else {
            None
        };

        // Check total descriptor budget (2 fds per pipe) BEFORE creating any
        // pipes or asking any source client to write, so the shell's reserve
        // is never breached and a dual-pipe read cannot partially fire.
        let needed_fds = (usize::from(clip_target.is_some()) + usize::from(sel_target.is_some())) * 2;
        if needed_fds > 0 {
            if let Err(over) = self.may_hold_descriptors(client_id, needed_fds) {
                self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &over.to_string());
                return;
            }
            if let Some((src_client, _, _)) = &clip_target
                && let Err(over) = self.may_hold_descriptors(*src_client, needed_fds)
            {
                self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &over.to_string());
                return;
            }
            if let Some((src_client, _, _)) = &sel_target
                && let Err(over) = self.may_hold_descriptors(*src_client, needed_fds)
            {
                self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &over.to_string());
                return;
            }
        }

        let clip_pipe: Option<(ClientId, u32, String, OwnedFd, OwnedFd)> = match clip_target {
            Some((src_client, src_obj, mime)) => match pipe_with(PipeFlags::CLOEXEC) {
                Ok((read_fd, write_fd)) => Some((src_client, src_obj, mime, read_fd, write_fd)),
                Err(err) => {
                    self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &err.to_string());
                    return;
                }
            },
            None => None,
        };
        let sel_pipe: Option<(ClientId, u32, String, OwnedFd, OwnedFd)> = match sel_target {
            Some((src_client, src_obj, mime)) => match pipe_with(PipeFlags::CLOEXEC) {
                Ok((read_fd, write_fd)) => Some((src_client, src_obj, mime, read_fd, write_fd)),
                Err(err) => {
                    drop(clip_pipe);
                    self.send_clipboard_refused(client_id, read_obj, reason::READ_FAILED, &err.to_string());
                    return;
                }
            },
            None => None,
        };

        let clip_read = clip_pipe.map(|(src_client, src_obj, mime, read_fd, write_fd)| {
            if let Some(client) = self.clients.get_mut(&src_client) {
                client.send(
                    src_obj,
                    wl_data_source::Event::Send {
                        mime_type: mime.clone(),
                        fd: write_fd,
                    },
                );
            }
            (mime, read_fd)
        });
        let sel_read = sel_pipe.map(|(src_client, src_obj, mime, read_fd, write_fd)| {
            if let Some(client) = self.clients.get_mut(&src_client) {
                client.send(
                    src_obj,
                    zwp_primary_selection_source_v1::Event::Send {
                        mime_type: mime.clone(),
                        fd: write_fd,
                    },
                );
            }
            (mime, read_fd)
        });

        if is_person {
            let session_id = self.shares.agent_session;
            self.shares.authorize_clipboard(session_id, &thread, token.as_deref());
            if clip_read.is_some() {
                self.emit_share_take(&thread, "clipboard", None);
            }
            if sel_read.is_some() {
                self.emit_share_take(&thread, "selection", None);
            }
        }

        if let Some(client) = self.clients.get_mut(&client_id)
            && client.objects.contains_key(&read_obj)
        {
            if want_clip.0 {
                match clip_read {
                    Some((mime_type, fd)) => client.send(read_obj, ReadEvent::Clipboard { mime_type, fd }),
                    None => client.send(read_obj, ReadEvent::ClipboardEmpty),
                }
            }
            if want_clip.1 {
                match sel_read {
                    Some((mime_type, fd)) => client.send(read_obj, ReadEvent::Selection { mime_type, fd }),
                    None => client.send(read_obj, ReadEvent::SelectionEmpty),
                }
            }
            client.send(read_obj, ReadEvent::Done);
        }
    }
}
