//! The Agent's pointer, keyboard, and clipboard (ADR 0046).
//!
//! Each thread gets a pointer, keyboard state, and clipboard/primary selection
//! of its own, separate from the person's seat. Input reaches an app through
//! that app's one `wl_seat`: Fulcrum tracks per-client wire keyboard and
//! pointer focus so every focus transition emits a true `leave` before `enter`,
//! `foot` always receives `enter` before any key, and no Agent key ever triggers
//! a compositor binding, the summon gesture, or the confirm chord.

use std::{
    collections::{BTreeMap, HashMap, VecDeque},
    time::{Duration, Instant},
};

use fulcrum_sys::xkb::{KeyStroke, Keyboard, KeymapNames};
use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use crate::{
    State,
    client::ClientId,
    control::{error_reply_with_code, parse_window_id},
    data_device::SourceId,
    event_loop::{TimerId, TimerKey},
    geometry::Rect,
    json::Value,
    primary_selection::PrimarySourceId,
    shares::{UseAuthorization, parse_thread_id},
    surface::SurfaceId,
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

const KEY_LEFTCTRL: u32 = 29;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_LEFTALT: u32 = 56;
const KEY_RIGHTALT: u32 = 100;
const KEY_LEFTMETA: u32 = 125;

/// Maximum UTF-8 bytes accepted in one `input_text` request (comfortably fits
/// within `control::MAX_FRAME`).
const MAX_INPUT_TEXT_BYTES: usize = 2048;
/// Maximum time an input op may wait for the target window to commit a frame.
pub const MAX_WAIT_MS: u64 = 5000;
/// Default wait when `"capture": true` is requested without an explicit `wait_ms`.
const DEFAULT_CAPTURE_WAIT_MS: u64 = 300;
/// Maximum number of recent Agent input serials kept for selection isolation.
const MAX_AGENT_SERIALS: usize = 512;
/// Intermediate motion steps sent during an `input_drag`.
const DRAG_STEPS: i32 = 8;

/// Who currently owns a client's wire `wl_keyboard` or `wl_pointer` focus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FocusHolder {
    Human,
    Agent(String),
}

/// Per-thread Agent pointer, keyboard, and clipboard state.
#[derive(Default)]
pub(crate) struct AgentThread {
    pub(crate) pointer_window: Option<SurfaceId>,
    pub(crate) pointer_pos: Option<(i32, i32)>,
    pub(crate) keyboard: Option<Keyboard>,
    pub(crate) clipboard: Option<SourceId>,
    pub(crate) primary: Option<PrimarySourceId>,
}

/// An Agent input op waiting for the target window to commit a new frame (or
/// time out) before returning done / a fresh capture.
pub(crate) struct PendingInputWait {
    pub(crate) conn_id: u64,
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    pub(crate) want_capture: bool,
    pub(crate) timer: TimerId,
}

#[derive(Default)]
pub(crate) struct AgentInput {
    pub(crate) threads: HashMap<String, AgentThread>,
    /// Which thread currently has its hands in a given window toplevel.
    pub(crate) window_owner: HashMap<SurfaceId, String>,
    /// Actual wire `wl_keyboard` focus currently entered on each client.
    pub(crate) client_keyboard_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Actual wire `wl_pointer` focus currently entered on each client.
    pub(crate) client_pointer_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Recent Wayland serials issued for Agent input events -> thread ID.
    agent_serials: VecDeque<(u32, String)>,
    next_wait: u64,
    pub(crate) pending_waits: HashMap<u64, PendingInputWait>,
}

impl AgentInput {
    pub(crate) fn record_serial(&mut self, serial: u32, thread: &str) {
        if self.agent_serials.len() >= MAX_AGENT_SERIALS {
            self.agent_serials.pop_front();
        }
        self.agent_serials.push_back((serial, thread.to_string()));
    }

    pub(crate) fn thread_for_serial(&self, serial: u32) -> Option<&str> {
        self.agent_serials
            .iter()
            .rev()
            .find(|(s, _)| *s == serial)
            .map(|(_, t)| t.as_str())
    }
}

struct AuthorizedWindow {
    surface: SurfaceId,
    client_id: ClientId,
    rect: Rect,
}

impl State {
    /// Whether an Agent connection has a pending wait-for-draw input reply.
    pub(crate) fn agent_has_pending_input_wait(&self, conn_id: u64) -> bool {
        self.agent_input.pending_waits.values().any(|p| p.conn_id == conn_id)
    }

    /// Determines whether a `set_selection` request from `client_id` with
    /// `serial` belongs to an Agent thread (returning `Some(thread)`) or to the
    /// person (`None`).
    pub(crate) fn agent_thread_for_selection(&self, client_id: ClientId, serial: u32) -> Option<String> {
        if let Some(thread) = self.agent_input.thread_for_serial(serial) {
            return Some(thread.to_string());
        }
        match self.agent_input.client_keyboard_focus.get(&client_id) {
            Some((_, FocusHolder::Agent(thread))) => Some(thread.clone()),
            _ => None,
        }
    }

    /// Stores a new clipboard `SourceId` on `thread`'s isolated Agent clipboard
    /// without touching the person's clipboard or clipboard history.
    pub(crate) fn set_agent_clipboard(&mut self, thread: &str, new: Option<SourceId>) {
        let old = {
            let entry = self.agent_input.threads.entry(thread.to_string()).or_default();
            std::mem::replace(&mut entry.clipboard, new)
        };
        if let Some(old) = old.filter(|old| Some(*old) != new) {
            self.cancel_source(old);
        }
        // Re-offer to any client whose keyboard is currently held by this Agent thread.
        let clients: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (_, holder))| matches!(holder, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for client_id in clients {
            self.offer_source_to_client(client_id, new);
        }
    }

    /// Stores a new primary selection on `thread`'s isolated Agent primary
    /// selection without touching the person's primary selection.
    pub(crate) fn set_agent_primary_selection(&mut self, thread: &str, new: Option<PrimarySourceId>) {
        let old = {
            let entry = self.agent_input.threads.entry(thread.to_string()).or_default();
            std::mem::replace(&mut entry.primary, new)
        };
        if let Some(old) = old.filter(|old| Some(*old) != new) {
            self.cancel_primary_source(old);
        }
        let clients: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (_, holder))| matches!(holder, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for client_id in clients {
            self.offer_primary_source_to_client(client_id, new);
        }
    }

    /// Clears a destroyed clipboard `SourceId` from any Agent thread that held it.
    pub(crate) fn forget_agent_clipboard_source(&mut self, source: SourceId) {
        let affected: Vec<String> = self
            .agent_input
            .threads
            .iter_mut()
            .filter_map(|(thread, st)| {
                if st.clipboard == Some(source) {
                    st.clipboard = None;
                    Some(thread.clone())
                } else {
                    None
                }
            })
            .collect();
        for thread in affected {
            let clients: Vec<ClientId> = self
                .agent_input
                .client_keyboard_focus
                .iter()
                .filter(|(_, (_, holder))| matches!(holder, FocusHolder::Agent(t) if t == &thread))
                .map(|(cid, _)| *cid)
                .collect();
            for client_id in clients {
                self.offer_source_to_client(client_id, None);
            }
        }
    }

    /// Clears a destroyed primary selection source from any Agent thread that held it.
    pub(crate) fn forget_agent_primary_source(&mut self, source: PrimarySourceId) {
        let affected: Vec<String> = self
            .agent_input
            .threads
            .iter_mut()
            .filter_map(|(thread, st)| {
                if st.primary == Some(source) {
                    st.primary = None;
                    Some(thread.clone())
                } else {
                    None
                }
            })
            .collect();
        for thread in affected {
            let clients: Vec<ClientId> = self
                .agent_input
                .client_keyboard_focus
                .iter()
                .filter(|(_, (_, holder))| matches!(holder, FocusHolder::Agent(t) if t == &thread))
                .map(|(cid, _)| *cid)
                .collect();
            for client_id in clients {
                self.offer_primary_source_to_client(client_id, None);
            }
        }
    }

    /// Sends a true `wl_keyboard.leave` on `client_id` if `client_id` currently
    /// has a wire keyboard focus entered.
    pub(crate) fn leave_client_keyboard(&mut self, client_id: ClientId) {
        let Some((surface, _)) = self.agent_input.client_keyboard_focus.remove(&client_id) else {
            return;
        };
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let serial = self.next_serial();
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Leave {
                        serial,
                        surface: ObjectId(object),
                    },
                );
            }
        }
    }

    /// Sends a true `wl_pointer.leave` on `client_id` if `client_id` currently
    /// has a wire pointer focus entered.
    pub(crate) fn leave_client_pointer(&mut self, client_id: ClientId) {
        let Some((surface, _)) = self.agent_input.client_pointer_focus.remove(&client_id) else {
            return;
        };
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let serial = self.next_serial();
        for pointer in self.objects_of(client_id, false) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                client.send(
                    pointer,
                    wl_pointer::Event::Leave {
                        serial,
                        surface: ObjectId(object),
                    },
                );
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
    }

    /// Ensures the person's seat keyboard focus surface is entered on its client
    /// with the person's clipboard/primary selection offered (restoring from any
    /// prior Agent keyboard hold on that same client).
    pub(crate) fn ensure_human_keyboard_focus(&mut self, focus: SurfaceId) {
        let Some(client_id) = self.surfaces.get(&focus).map(|s| s.client) else {
            return;
        };
        if self.agent_input.client_keyboard_focus.get(&client_id) == Some(&(focus, FocusHolder::Human)) {
            return;
        }
        self.leave_client_keyboard(client_id);
        self.offer_selection(client_id);
        self.offer_primary_selection(client_id);
        let serial = self.next_serial();
        for keyboard in self.objects_of(client_id, true) {
            self.send_keyboard_enter(client_id, keyboard, focus, serial);
        }
        self.agent_input
            .client_keyboard_focus
            .insert(client_id, (focus, FocusHolder::Human));
    }

    /// Ensures `client_id` has wire keyboard focus on `surface` for Agent
    /// `thread`, sending a true `leave` if another surface (human or Agent) was
    /// entered on that client and offering ONLY `thread`'s isolated clipboard
    /// and primary selection.
    fn ensure_agent_keyboard_focus(&mut self, thread: &str, client_id: ClientId, surface: SurfaceId) {
        let wanted = (surface, FocusHolder::Agent(thread.to_string()));
        if self.agent_input.client_keyboard_focus.get(&client_id) == Some(&wanted) {
            return;
        }
        self.leave_client_keyboard(client_id);
        let (clip, prim) = self
            .agent_input
            .threads
            .get(thread)
            .map(|t| (t.clipboard, t.primary))
            .unwrap_or((None, None));
        self.offer_source_to_client(client_id, clip);
        self.offer_primary_source_to_client(client_id, prim);
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Enter {
                        serial,
                        surface: ObjectId(object),
                        keys: Vec::new(),
                    },
                );
                client.send(
                    keyboard,
                    wl_keyboard::Event::Modifiers {
                        serial,
                        mods_depressed: modifiers.depressed,
                        mods_latched: modifiers.latched,
                        mods_locked: modifiers.locked,
                        group: modifiers.group,
                    },
                );
            }
        }
        self.agent_input.client_keyboard_focus.insert(client_id, wanted);
    }

    fn ensure_agent_keyboard(&mut self, thread: &str) -> Option<&mut Keyboard> {
        let layout = self.seat.input.layout.clone();
        let entry = self.agent_input.threads.entry(thread.to_string()).or_default();
        if entry.keyboard.is_none() {
            let names = KeymapNames {
                layout,
                ..Default::default()
            };
            entry.keyboard = Keyboard::new(&names)
                .or_else(|_| Keyboard::new(&KeymapNames::default()))
                .ok();
        }
        entry.keyboard.as_mut()
    }

    /// Rebuilds per-thread Agent xkb states when the person changes keyboard layout.
    pub(crate) fn agent_input_layout_changed(&mut self) {
        for thread in self.agent_input.threads.values_mut() {
            thread.keyboard = None;
        }
    }

    /// Cleans up Agent focus tracking when a surface is destroyed or unmapped.
    pub(crate) fn agent_input_surface_removed(&mut self, surface: SurfaceId) {
        self.agent_input.client_keyboard_focus.retain(|_, (s, _)| *s != surface);
        self.agent_input.client_pointer_focus.retain(|_, (s, _)| *s != surface);
    }

    /// Cleans up Agent focus tracking when a client disconnects.
    pub(crate) fn agent_input_client_disconnected(&mut self, client_id: ClientId) {
        self.agent_input.client_keyboard_focus.remove(&client_id);
        self.agent_input.client_pointer_focus.remove(&client_id);
    }

    /// Releases window ownership and cancels waits when a window closes.
    pub(crate) fn agent_input_window_closed(&mut self, surface: SurfaceId) {
        self.agent_input.window_owner.remove(&surface);
        self.agent_input_surface_removed(surface);
        for st in self.agent_input.threads.values_mut() {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
            }
        }
        self.cancel_pending_input_waits(|p| p.surface == surface, "not_found", "window closed");
    }

    /// Returns the Agent thread currently holding wire keyboard or pointer focus
    /// on `client_id`, if any.
    pub(crate) fn agent_focus_holder_for_client(&self, client_id: ClientId) -> Option<String> {
        if let Some((_, FocusHolder::Agent(tid))) = self.agent_input.client_keyboard_focus.get(&client_id) {
            return Some(tid.clone());
        }
        if let Some((_, FocusHolder::Agent(tid))) = self.agent_input.client_pointer_focus.get(&client_id) {
            return Some(tid.clone());
        }
        None
    }

    /// Releases windows on a removed display and cancels their waits.
    pub(crate) fn agent_input_display_removed(&mut self) {
        let Some(conn_id) = self.active_agent_conn_id() else {
            return;
        };
        let to_release: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter_map(|(&surface, thread)| {
                let disp = self
                    .output_of_window(surface)
                    .and_then(|n| self.outputs.iter().find(|o| o.number == n))
                    .map(|o| o.name.clone());
                matches!(
                    self.shares.authorize_use(conn_id, thread, surface, disp.as_deref()),
                    UseAuthorization::Denied
                )
                .then_some(surface)
            })
            .collect();
        for surface in to_release {
            self.release_window_ownership(surface);
        }
    }

    /// Releases all non-authorized windows owned by `thread` after share revocation.
    pub(crate) fn agent_input_share_revoked(&mut self, thread: &str) {
        let conn_id = self.active_agent_conn_id();
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
            let disp = self
                .output_of_window(surface)
                .and_then(|n| self.outputs.iter().find(|o| o.number == n))
                .map(|o| o.name.clone());
            let still_ok = conn_id.is_some_and(|cid| {
                !matches!(
                    self.shares.authorize_use(cid, thread, surface, disp.as_deref()),
                    UseAuthorization::Denied
                )
            });
            if !still_ok {
                self.release_window_ownership(surface);
                self.cancel_pending_input_waits(
                    |p| p.thread == thread && p.surface == surface,
                    "not_shared",
                    "use share was revoked",
                );
            }
        }
    }

    /// Tears down all Agent state for `thread` when the thread ends.
    pub(crate) fn agent_input_thread_ended(&mut self, thread: &str) {
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
            self.release_window_ownership(surface);
        }
        let kb_clients: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in kb_clients {
            self.leave_client_keyboard(cid);
        }
        let ptr_clients: Vec<ClientId> = self
            .agent_input
            .client_pointer_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in ptr_clients {
            self.leave_client_pointer(cid);
        }
        if let Some(st) = self.agent_input.threads.remove(thread) {
            if let Some(src) = st.clipboard {
                self.cancel_source(src);
            }
            if let Some(src) = st.primary {
                self.cancel_primary_source(src);
            }
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "thread ended");
    }

    /// Rebinds `from` (`pending:...`) to `thread` on `bind_share`.
    pub(crate) fn agent_input_rebind_thread(&mut self, from: &str, thread: &str) {
        if let Some(st) = self.agent_input.threads.remove(from) {
            self.agent_input.threads.insert(thread.to_string(), st);
        }
        for owner in self.agent_input.window_owner.values_mut() {
            if owner == from {
                *owner = thread.to_string();
            }
        }
        for (_, holder) in self.agent_input.client_keyboard_focus.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(thread.to_string());
            }
        }
        for (_, holder) in self.agent_input.client_pointer_focus.values_mut() {
            if matches!(holder, FocusHolder::Agent(t) if t == from) {
                *holder = FocusHolder::Agent(thread.to_string());
            }
        }
        for (_, t) in &mut self.agent_input.agent_serials {
            if t == from {
                *t = thread.to_string();
            }
        }
        for pending in self.agent_input.pending_waits.values_mut() {
            if pending.thread == from {
                pending.thread = thread.to_string();
            }
        }
    }

    /// Cancels pending Agent waits when the desktop locks.
    pub(crate) fn agent_input_on_lock(&mut self) {
        self.cancel_pending_input_waits(|_| true, "locked", "the desktop is locked");
    }

    /// Tears down all Agent pointer/keyboard/clipboard state when Lever disconnects.
    pub(crate) fn agent_input_disconnected(&mut self, conn_id: u64) {
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| p.conn_id == conn_id)
            .map(|(id, _)| *id)
            .collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
            }
        }
        let threads: Vec<String> = self.agent_input.threads.keys().cloned().collect();
        for thread in threads {
            self.agent_input_thread_ended(&thread);
        }
        self.agent_input.window_owner.clear();
        self.agent_input.agent_serials.clear();
    }

    fn release_window_ownership(&mut self, surface: SurfaceId) {
        let Some(thread) = self.agent_input.window_owner.remove(&surface) else {
            return;
        };
        if let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) {
            if matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if *s == surface && t == &thread
            ) {
                self.leave_client_keyboard(client_id);
                // If the person's keyboard focus belongs to this same client, restore it cleanly.
                if let Some(human_focus) = self.seat.keyboard_focus
                    && self.surfaces.get(&human_focus).is_some_and(|s| s.client == client_id)
                {
                    self.ensure_human_keyboard_focus(human_focus);
                }
            }
            if matches!(
                self.agent_input.client_pointer_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if self.root_of(*s) == surface && t == &thread
            ) {
                self.leave_client_pointer(client_id);
            }
        }
    }

    /// Agent socket op `end_turn`: ends turn-scoped (`once`) use shares for
    /// `thread` and releases window ownership held by `thread`.
    pub(crate) fn agent_end_turn(&mut self, request: &BTreeMap<String, Value>) -> Result<String, String> {
        let thread = parse_thread_id(request.get("thread"))?;
        self.shares.end_turn_use_shares(&thread);
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
            self.release_window_ownership(surface);
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "turn ended");
        Ok("{\"reply\":\"ok\"}".to_string())
    }

    /// Validates authorization, lock state, visibility, display-use rules,
    /// protected surfaces, and single-thread exclusivity for one Agent input op.
    /// Does not claim `window_owner` until `claim_window_owner` is called so a
    /// later validation failure (such as a bad drag endpoint or unknown key)
    /// never leaks window ownership.
    fn validate_authorized_window(
        &self,
        conn_id: u64,
        thread: &str,
        id_val: Option<&Value>,
        points: &[(i32, i32)],
    ) -> Result<AuthorizedWindow, (&'static str, String)> {
        let id_str = match id_val {
            Some(Value::String(s)) if !s.is_empty() => s.as_str(),
            _ => return Err(("invalid_request", "id must be a non-empty window ID string".into())),
        };
        let Some(surface) = parse_window_id(id_str) else {
            return Err(("invalid_request", "invalid window ID".into()));
        };
        if self.locked() {
            return Err(("locked", "the desktop is locked".into()));
        }
        let Some(window_idx) = self
            .windows
            .iter()
            .position(|w| w.surface == surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "no such window".into()));
        };
        if !self.is_window_visibly_on_screen(surface) {
            return Err(("not_visible", "window is not visible on the current workspace".into()));
        }
        let rect = self.window_rect(&self.windows[window_idx]);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area".into()));
        }
        let window_display = self
            .output_of_window(surface)
            .and_then(|number| self.outputs.iter().find(|o| o.number == number))
            .map(|o| o.name.clone());
        let auth = self
            .shares
            .authorize_use(conn_id, thread, surface, window_display.as_deref());
        if auth == UseAuthorization::Denied {
            return Err(("not_shared", "window is not shared for use with this thread".into()));
        }
        if let Some(owner) = self.agent_input.window_owner.get(&surface)
            && owner != thread
        {
            return Err(("in_use", "another thread is currently using this window".into()));
        }
        for &(x, y) in points {
            if x < 0 || y < 0 || x >= rect.width || y >= rect.height {
                return Err((
                    "invalid_request",
                    format!(
                        "coordinates ({x}, {y}) are outside window bounds {}x{}",
                        rect.width, rect.height
                    ),
                ));
            }
            let (dx, dy) = (rect.x + x, rect.y + y);
            if let UseAuthorization::Display(ref disp_name) = auth {
                let on_disp = self
                    .outputs
                    .iter()
                    .find(|o| o.name == *disp_name)
                    .is_some_and(|o| o.rect().contains(dx, dy));
                if !on_disp {
                    return Err((
                        "not_shared",
                        format!("target point is outside shared display {disp_name}"),
                    ));
                }
            }
            // Protected surfaces (bar, Agent's surface, ask, lock screen) stay
            // out of reach whatever is shared.
            if let Some((hit_surface, _)) = self.surface_under(f64::from(dx), f64::from(dy)) {
                let hit_root = self.root_of(hit_surface);
                let is_shell_layer = self.layers.iter().any(|l| l.surface == hit_root);
                if is_shell_layer || self.is_agent_surface_root(hit_surface) || self.is_lock_screen(hit_root) {
                    return Err((
                        "not_shared",
                        "protected shell surfaces cannot be reached by the Agent's pointer".into(),
                    ));
                }
                if matches!(auth, UseAuthorization::Display(_)) {
                    let hit_toplevel = self.toplevel_of(hit_root).unwrap_or(hit_root);
                    if hit_toplevel != surface {
                        return Err((
                            "not_shared",
                            "another window covers that point on the shared display".into(),
                        ));
                    }
                }
            }
        }
        let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) else {
            return Err(("not_found", "window client is gone".into()));
        };
        Ok(AuthorizedWindow {
            surface,
            client_id,
            rect,
        })
    }

    fn resolve_authorized_window(
        &mut self,
        conn_id: u64,
        thread: &str,
        id_val: Option<&Value>,
        points: &[(i32, i32)],
    ) -> Result<AuthorizedWindow, (&'static str, String)> {
        let target = self.validate_authorized_window(conn_id, thread, id_val, points)?;
        self.agent_input.window_owner.insert(target.surface, thread.to_string());
        Ok(target)
    }

    /// Resolves `(x, y)` in window-local logical coordinates to the hit surface
    /// within `window`'s tree and surface-local coordinates `(sx, sy)`.
    fn hit_window_local(&self, window: SurfaceId, rect: Rect, local: (i32, i32)) -> (SurfaceId, (f64, f64)) {
        let Some(win) = self.windows.iter().find(|w| w.surface == window) else {
            return (window, (f64::from(local.0), f64::from(local.1)));
        };
        let desktop = (rect.x + local.0, rect.y + local.1);
        let origin = self.window_origin(win);
        if let Some((hit, hit_origin)) = self.tree_hit(window, origin, desktop, 0) {
            return (
                hit,
                (f64::from(desktop.0 - hit_origin.0), f64::from(desktop.1 - hit_origin.1)),
            );
        }
        (
            window,
            (f64::from(desktop.0 - origin.0), f64::from(desktop.1 - origin.1)),
        )
    }

    /// Moves thread's Agent pointer to `(x, y)` in window-local coordinates,
    /// sending `wl_pointer.enter` / `motion` + `frame` without touching the
    /// person's pointer.
    fn send_agent_pointer_move(&mut self, thread: &str, target: &AuthorizedWindow, local: (i32, i32)) {
        let (hit_surface, (sx, sy)) = self.hit_window_local(target.surface, target.rect, local);
        let Some((client_id, object)) = self.surfaces.get(&hit_surface).map(|s| (s.client, s.object)) else {
            return;
        };
        let time = self.start_time.elapsed().as_millis() as u32;
        let fx = Fixed::from_f64(sx);
        let fy = Fixed::from_f64(sy);
        let wanted = (hit_surface, FocusHolder::Agent(thread.to_string()));
        let already_entered = self.agent_input.client_pointer_focus.get(&client_id) == Some(&wanted);
        if !already_entered {
            self.leave_client_pointer(client_id);
            let serial = self.next_serial();
            self.agent_input.record_serial(serial, thread);
            for pointer in self.objects_of(client_id, false) {
                if let Some(client) = self.clients.get_mut(&client_id) {
                    let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                    client.send(
                        pointer,
                        wl_pointer::Event::Enter {
                            serial,
                            surface: ObjectId(object),
                            surface_x: fx,
                            surface_y: fy,
                        },
                    );
                    if version >= 5 {
                        client.send(pointer, wl_pointer::Event::Frame);
                    }
                }
            }
            self.agent_input.client_pointer_focus.insert(client_id, wanted);
        } else {
            for pointer in self.objects_of(client_id, false) {
                if let Some(client) = self.clients.get_mut(&client_id) {
                    let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                    client.send(
                        pointer,
                        wl_pointer::Event::Motion {
                            time,
                            surface_x: fx,
                            surface_y: fy,
                        },
                    );
                    if version >= 5 {
                        client.send(pointer, wl_pointer::Event::Frame);
                    }
                }
            }
        }
        let st = self.agent_input.threads.entry(thread.to_string()).or_default();
        st.pointer_window = Some(target.surface);
        st.pointer_pos = Some(local);
    }

    fn send_agent_pointer_button(&mut self, thread: &str, client_id: ClientId, button: u32, pressed: bool) {
        if pressed {
            // Ensure pointer-only paste (Edit -> Paste or middle-click) sees only
            // this Agent thread's own clipboard and primary selection, never the person's.
            let clip = self.agent_input.threads.get(thread).and_then(|t| t.clipboard);
            let prim = self.agent_input.threads.get(thread).and_then(|t| t.primary);
            self.offer_source_to_client(client_id, clip);
            self.offer_primary_source_to_client(client_id, prim);
        }
        let time = self.start_time.elapsed().as_millis() as u32;
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
        let state = if pressed {
            wl_pointer::button_state::PRESSED
        } else {
            wl_pointer::button_state::RELEASED
        };
        for pointer in self.objects_of(client_id, false) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                client.send(
                    pointer,
                    wl_pointer::Event::Button {
                        serial,
                        time,
                        button,
                        state,
                    },
                );
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
    }

    fn send_agent_pointer_scroll(&mut self, client_id: ClientId, dx: i32, dy: i32) {
        let time = self.start_time.elapsed().as_millis() as u32;
        for pointer in self.objects_of(client_id, false) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                let version = client.objects.get(&pointer).map_or(1, |o| o.version);
                if version >= 5 {
                    client.send(
                        pointer,
                        wl_pointer::Event::AxisSource {
                            axis_source: wl_pointer::axis_source::WHEEL,
                        },
                    );
                }
                if dy != 0 {
                    if version >= 5 {
                        client.send(
                            pointer,
                            wl_pointer::Event::AxisDiscrete {
                                axis: wl_pointer::axis::VERTICAL_SCROLL,
                                discrete: dy,
                            },
                        );
                    }
                    client.send(
                        pointer,
                        wl_pointer::Event::Axis {
                            time,
                            axis: wl_pointer::axis::VERTICAL_SCROLL,
                            value: Fixed::from_f64(f64::from(dy) * 15.0),
                        },
                    );
                }
                if dx != 0 {
                    if version >= 5 {
                        client.send(
                            pointer,
                            wl_pointer::Event::AxisDiscrete {
                                axis: wl_pointer::axis::HORIZONTAL_SCROLL,
                                discrete: dx,
                            },
                        );
                    }
                    client.send(
                        pointer,
                        wl_pointer::Event::Axis {
                            time,
                            axis: wl_pointer::axis::HORIZONTAL_SCROLL,
                            value: Fixed::from_f64(f64::from(dx) * 15.0),
                        },
                    );
                }
                if version >= 5 {
                    client.send(pointer, wl_pointer::Event::Frame);
                }
            }
        }
    }

    /// Sends one evdev key press or release directly to `client_id` using
    /// `thread`'s own xkb state. Never runs Fulcrum bindings.
    fn send_agent_evdev_key(&mut self, thread: &str, client_id: ClientId, evdev: u32, pressed: bool) {
        let (changed, modifiers) = match self.ensure_agent_keyboard(thread) {
            Some(kb) => {
                let changed = kb.update(evdev + 8, pressed);
                (changed, kb.modifiers())
            }
            None => (false, Default::default()),
        };
        let time = self.start_time.elapsed().as_millis() as u32;
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
        let state = if pressed {
            wl_keyboard::key_state::PRESSED
        } else {
            wl_keyboard::key_state::RELEASED
        };
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Key {
                        serial,
                        time,
                        key: evdev,
                        state,
                    },
                );
                if changed {
                    client.send(
                        keyboard,
                        wl_keyboard::Event::Modifiers {
                            serial,
                            mods_depressed: modifiers.depressed,
                            mods_latched: modifiers.latched,
                            mods_locked: modifiers.locked,
                            group: modifiers.group,
                        },
                    );
                }
            }
        }
    }

    /// Finishes an input op: either returns immediately or defers the reply
    /// until `surface` commits a frame (or `wait_ms` expires).
    fn finish_or_wait_input(
        &mut self,
        conn_id: u64,
        thread: &str,
        surface: SurfaceId,
        request: &BTreeMap<String, Value>,
    ) -> Option<String> {
        let want_capture = match request.get("capture") {
            None | Some(Value::Null) => false,
            Some(Value::Bool(b)) => *b,
            _ => return Some(error_reply_with_code("invalid_request", "capture must be a boolean")),
        };
        let wait_ms = match request.get("wait_ms") {
            None | Some(Value::Null) => {
                if want_capture {
                    DEFAULT_CAPTURE_WAIT_MS
                } else {
                    0
                }
            }
            Some(Value::Number(n)) if *n >= 0 && (*n as u64) <= MAX_WAIT_MS => *n as u64,
            _ => {
                return Some(error_reply_with_code(
                    "invalid_request",
                    &format!("wait_ms must be 0..={MAX_WAIT_MS}"),
                ));
            }
        };
        if wait_ms == 0 {
            return Some(self.build_input_done_reply(thread, surface, false, want_capture));
        }
        self.agent_input.next_wait += 1;
        let wait_id = self.agent_input.next_wait;
        let timer = self.event_loop.set_timer(
            Instant::now() + Duration::from_millis(wait_ms),
            TimerKey::AgentInputWait(wait_id),
        );
        self.agent_input.pending_waits.insert(
            wait_id,
            PendingInputWait {
                conn_id,
                thread: thread.to_string(),
                surface,
                want_capture,
                timer,
            },
        );
        None
    }

    fn build_input_done_reply(&mut self, thread: &str, surface: SurfaceId, drawn: bool, want_capture: bool) -> String {
        if !want_capture {
            return format!(r#"{{"reply":"input_done","drawn":{drawn}}}"#);
        }
        match self.render_window_capture_fields(thread, surface) {
            Ok(fields) => format!(r#"{{"reply":"input_done","drawn":{drawn},"capture":{{{fields}}}}}"#),
            Err((code, msg)) => error_reply_with_code(code, &msg),
        }
    }

    /// Called when any surface commits a buffer; wakes any Agent input op
    /// waiting for that window to draw.
    pub(crate) fn agent_input_surface_committed(&mut self, surface: SurfaceId) {
        let root = self.root_of(surface);
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        let ready: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| p.surface == toplevel)
            .map(|(id, _)| *id)
            .collect();
        for id in ready {
            if let Some(pending) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(pending.timer);
                let reply = self.build_input_done_reply(&pending.thread, pending.surface, true, pending.want_capture);
                self.finish_agent_async_reply(pending.conn_id, &reply);
            }
        }
    }

    /// Event loop timer callback when a wait-for-draw input op times out.
    pub(crate) fn agent_input_wait_timeout(&mut self, wait_id: u64) {
        let Some(pending) = self.agent_input.pending_waits.remove(&wait_id) else {
            return;
        };
        let reply = self.build_input_done_reply(&pending.thread, pending.surface, false, pending.want_capture);
        self.finish_agent_async_reply(pending.conn_id, &reply);
    }

    fn cancel_pending_input_waits(&mut self, pred: impl Fn(&PendingInputWait) -> bool, code: &str, message: &str) {
        let ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| pred(p))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(pending) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(pending.timer);
                let reply = error_reply_with_code(code, message);
                self.finish_agent_async_reply(pending.conn_id, &reply);
            }
        }
    }

    // -------------------------------------------------------------------------
    // Agent socket ops
    // -------------------------------------------------------------------------

    pub(crate) fn agent_input_click(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(t) => t,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let (x, y) = match parse_point(request, "x", "y") {
            Ok(pt) => pt,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let button = match request.get("button") {
            None | Some(Value::Null) => BTN_LEFT,
            other => match parse_button(other) {
                Ok(b) => b,
                Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
            },
        };
        let count = match request.get("count") {
            None | Some(Value::Null) => 1u32,
            Some(Value::Number(n)) if (1..=3).contains(n) => *n as u32,
            _ => return Some(error_reply_with_code("invalid_request", "count must be 1, 2, or 3")),
        };
        let target = match self.resolve_authorized_window(conn_id, &thread, request.get("id"), &[(x, y)]) {
            Ok(t) => t,
            Err((code, msg)) => return Some(error_reply_with_code(code, &msg)),
        };
        self.send_agent_pointer_move(&thread, &target, (x, y));
        for _ in 0..count {
            self.send_agent_pointer_button(&thread, target.client_id, button, true);
            self.send_agent_pointer_button(&thread, target.client_id, button, false);
        }
        self.finish_or_wait_input(conn_id, &thread, target.surface, request)
    }

    pub(crate) fn agent_input_drag(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(t) => t,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let (fx, fy) = match parse_point(request, "from_x", "from_y") {
            Ok(pt) => pt,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let (tx, ty) = match parse_point(request, "to_x", "to_y") {
            Ok(pt) => pt,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let button = match request.get("button") {
            None | Some(Value::Null) => BTN_LEFT,
            other => match parse_button(other) {
                Ok(b) => b,
                Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
            },
        };
        // Validate both endpoints before claiming window ownership or delivering any event.
        let target = match self.resolve_authorized_window(conn_id, &thread, request.get("id"), &[(fx, fy), (tx, ty)]) {
            Ok(t) => t,
            Err((code, msg)) => return Some(error_reply_with_code(code, &msg)),
        };
        self.send_agent_pointer_move(&thread, &target, (fx, fy));
        self.send_agent_pointer_button(&thread, target.client_id, button, true);
        for step in 1..=DRAG_STEPS {
            let ix = fx + ((tx - fx) * step) / DRAG_STEPS;
            let iy = fy + ((ty - fy) * step) / DRAG_STEPS;
            self.send_agent_pointer_move(&thread, &target, (ix, iy));
        }
        self.send_agent_pointer_button(&thread, target.client_id, button, false);
        self.finish_or_wait_input(conn_id, &thread, target.surface, request)
    }

    pub(crate) fn agent_input_scroll(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(t) => t,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let (x, y) = match parse_point(request, "x", "y") {
            Ok(pt) => pt,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let dx = match request.get("dx") {
            None | Some(Value::Null) => 0i32,
            Some(Value::Number(n)) if (-100..=100).contains(n) => *n as i32,
            _ => {
                return Some(error_reply_with_code(
                    "invalid_request",
                    "dx must be an integer in -100..=100",
                ));
            }
        };
        let dy = match request.get("dy") {
            None | Some(Value::Null) => 0i32,
            Some(Value::Number(n)) if (-100..=100).contains(n) => *n as i32,
            _ => {
                return Some(error_reply_with_code(
                    "invalid_request",
                    "dy must be an integer in -100..=100",
                ));
            }
        };
        if dx == 0 && dy == 0 {
            return Some(error_reply_with_code(
                "invalid_request",
                "scroll requires non-zero dx or dy",
            ));
        }
        let target = match self.resolve_authorized_window(conn_id, &thread, request.get("id"), &[(x, y)]) {
            Ok(t) => t,
            Err((code, msg)) => return Some(error_reply_with_code(code, &msg)),
        };
        self.send_agent_pointer_move(&thread, &target, (x, y));
        self.send_agent_pointer_scroll(target.client_id, dx, dy);
        self.finish_or_wait_input(conn_id, &thread, target.surface, request)
    }

    pub(crate) fn agent_input_key(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(t) => t,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let key_spec = match request.get("key") {
            Some(Value::String(s)) if !s.trim().is_empty() => s.clone(),
            _ => {
                return Some(error_reply_with_code(
                    "invalid_request",
                    "key must be a non-empty string",
                ));
            }
        };
        let target = match self.validate_authorized_window(conn_id, &thread, request.get("id"), &[]) {
            Ok(t) => t,
            Err((code, msg)) => return Some(error_reply_with_code(code, &msg)),
        };
        let (modifiers, main_evdev) = match self.resolve_key_chord(&thread, &key_spec) {
            Ok(parsed) => parsed,
            Err(err) => return Some(error_reply_with_code("invalid_request", &err)),
        };
        self.agent_input.window_owner.insert(target.surface, thread.clone());
        self.ensure_agent_keyboard_focus(&thread, target.client_id, target.surface);
        for &m in &modifiers {
            self.send_agent_evdev_key(&thread, target.client_id, m, true);
        }
        if let Some(evdev) = main_evdev {
            self.send_agent_evdev_key(&thread, target.client_id, evdev, true);
            self.send_agent_evdev_key(&thread, target.client_id, evdev, false);
        }
        for &m in modifiers.iter().rev() {
            self.send_agent_evdev_key(&thread, target.client_id, m, false);
        }
        self.finish_or_wait_input(conn_id, &thread, target.surface, request)
    }

    pub(crate) fn agent_input_text(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(t) => t,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let text = match request.get("text") {
            Some(Value::String(s)) if !s.is_empty() && s.len() <= MAX_INPUT_TEXT_BYTES => s.clone(),
            Some(Value::String(s)) if s.is_empty() => {
                return Some(error_reply_with_code("invalid_request", "text must not be empty"));
            }
            Some(Value::String(_)) => {
                return Some(error_reply_with_code(
                    "invalid_request",
                    &format!("text exceeds {MAX_INPUT_TEXT_BYTES} bytes"),
                ));
            }
            _ => return Some(error_reply_with_code("invalid_request", "text must be a UTF-8 string")),
        };
        let target = match self.validate_authorized_window(conn_id, &thread, request.get("id"), &[]) {
            Ok(t) => t,
            Err((code, msg)) => return Some(error_reply_with_code(code, &msg)),
        };
        let mut strokes: Vec<KeyStroke> = Vec::with_capacity(text.len());
        {
            let Some(kb) = self.ensure_agent_keyboard(&thread) else {
                return Some(error_reply_with_code("unavailable", "no keymap available"));
            };
            for ch in text.chars() {
                let Some(stroke) = kb.lookup_char(ch) else {
                    return Some(error_reply_with_code(
                        "invalid_request",
                        &format!("character {ch:?} is not available in the active keyboard layout"),
                    ));
                };
                strokes.push(stroke);
            }
        }
        self.agent_input.window_owner.insert(target.surface, thread.clone());
        self.ensure_agent_keyboard_focus(&thread, target.client_id, target.surface);
        for stroke in strokes {
            if stroke.level3 {
                self.send_agent_evdev_key(&thread, target.client_id, KEY_RIGHTALT, true);
            }
            if stroke.shift {
                self.send_agent_evdev_key(&thread, target.client_id, KEY_LEFTSHIFT, true);
            }
            self.send_agent_evdev_key(&thread, target.client_id, stroke.evdev, true);
            self.send_agent_evdev_key(&thread, target.client_id, stroke.evdev, false);
            if stroke.shift {
                self.send_agent_evdev_key(&thread, target.client_id, KEY_LEFTSHIFT, false);
            }
            if stroke.level3 {
                self.send_agent_evdev_key(&thread, target.client_id, KEY_RIGHTALT, false);
            }
        }
        self.finish_or_wait_input(conn_id, &thread, target.surface, request)
    }

    pub(crate) fn agent_input_wait(&mut self, conn_id: u64, request: &BTreeMap<String, Value>) -> Option<String> {
        let thread = match parse_thread_id(request.get("thread")) {
            Ok(t) => t,
            Err(e) => return Some(error_reply_with_code("invalid_request", &e)),
        };
        let target = match self.resolve_authorized_window(conn_id, &thread, request.get("id"), &[]) {
            Ok(t) => t,
            Err((code, msg)) => return Some(error_reply_with_code(code, &msg)),
        };
        let mut adjusted = request.clone();
        if !adjusted.contains_key("wait_ms") {
            adjusted.insert("wait_ms".into(), Value::Number(DEFAULT_CAPTURE_WAIT_MS as i64));
        }
        self.finish_or_wait_input(conn_id, &thread, target.surface, &adjusted)
    }

    /// Parses a key or chord specification like `"Return"`, `"Ctrl+c"`,
    /// `"Ctrl+Shift+V"`, or `"Super+Space"` into `(modifier_evdevs, main_evdev)`.
    fn resolve_key_chord(&mut self, thread: &str, spec: &str) -> Result<(Vec<u32>, Option<u32>), String> {
        let parts = split_key_chord(spec);
        if parts.is_empty() {
            return Err("empty key specification".into());
        }
        let mut modifiers = Vec::new();
        let mut main_part: Option<&str> = None;
        for (idx, part) in parts.iter().enumerate() {
            let is_last = idx + 1 == parts.len();
            if let Some(mod_key) = parse_modifier_evdev(part) {
                if !modifiers.contains(&mod_key) {
                    modifiers.push(mod_key);
                }
            } else if is_last {
                main_part = Some(*part);
            } else {
                return Err(format!("unknown modifier {part:?} in key chord {spec:?}"));
            }
        }
        let Some(main_name) = main_part else {
            return Ok((modifiers, None));
        };
        let Some(kb) = self.ensure_agent_keyboard(thread) else {
            return Err("no keymap available".into());
        };
        let stroke =
            resolve_named_key(kb, main_name).ok_or_else(|| format!("unknown key {main_name:?} in {spec:?}"))?;
        if stroke.level3 && !modifiers.contains(&KEY_RIGHTALT) {
            modifiers.push(KEY_RIGHTALT);
        }
        if stroke.shift && !modifiers.contains(&KEY_LEFTSHIFT) {
            modifiers.push(KEY_LEFTSHIFT);
        }
        Ok((modifiers, Some(stroke.evdev)))
    }
}

fn parse_point(request: &BTreeMap<String, Value>, kx: &str, ky: &str) -> Result<(i32, i32), String> {
    let x = match request.get(kx) {
        Some(Value::Number(n)) => i32::try_from(*n).map_err(|_| format!("{kx} out of range"))?,
        _ => return Err(format!("{kx} must be a whole number")),
    };
    let y = match request.get(ky) {
        Some(Value::Number(n)) => i32::try_from(*n).map_err(|_| format!("{ky} out of range"))?,
        _ => return Err(format!("{ky} must be a whole number")),
    };
    Ok((x, y))
}

fn parse_button(val: Option<&Value>) -> Result<u32, String> {
    match val {
        Some(Value::String(s)) if s == "left" => Ok(BTN_LEFT),
        Some(Value::String(s)) if s == "right" => Ok(BTN_RIGHT),
        Some(Value::String(s)) if s == "middle" => Ok(BTN_MIDDLE),
        _ => Err("button must be \"left\", \"right\", or \"middle\"".into()),
    }
}

fn split_key_chord(spec: &str) -> Vec<&str> {
    let trimmed = spec.trim();
    if trimmed == "+" {
        return vec!["+"];
    }
    let mut parts = Vec::new();
    let mut start = 0;
    let bytes = trimmed.as_bytes();
    while start < bytes.len() {
        if let Some(rel) = trimmed[start..].find('+') {
            let end = start + rel;
            if end == start {
                // Consecutive `+` means the literal `+` key itself (e.g. `Ctrl++`).
                parts.push("+");
                start = end + 1;
            } else {
                parts.push(trimmed[start..end].trim());
                start = end + 1;
                if start == bytes.len() {
                    parts.push("+");
                }
            }
        } else {
            parts.push(trimmed[start..].trim());
            break;
        }
    }
    parts.into_iter().filter(|p| !p.is_empty()).collect()
}

fn parse_modifier_evdev(name: &str) -> Option<u32> {
    match name.to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "control_l" | "lctrl" => Some(KEY_LEFTCTRL),
        "shift" | "shift_l" | "lshift" => Some(KEY_LEFTSHIFT),
        "alt" | "alt_l" | "lalt" | "mod1" => Some(KEY_LEFTALT),
        "super" | "meta" | "super_l" | "meta_l" | "mod4" | "win" | "cmd" => Some(KEY_LEFTMETA),
        _ => None,
    }
}

fn resolve_named_key(kb: &Keyboard, name: &str) -> Option<KeyStroke> {
    let mut chars = name.chars();
    if let (Some(ch), None) = (chars.next(), chars.next())
        && let Some(found) = kb.lookup_char(ch)
    {
        return Some(found);
    }
    let canonical = match name.to_ascii_lowercase().as_str() {
        "enter" | "return" => "Return",
        "esc" | "escape" => "Escape",
        "backspace" | "bs" => "BackSpace",
        "tab" => "Tab",
        "space" => "space",
        "delete" | "del" => "Delete",
        "insert" | "ins" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" | "page_up" | "pgup" => "Page_Up",
        "pagedown" | "page_down" | "pgdn" => "Page_Down",
        "up" | "arrowup" => "Up",
        "down" | "arrowdown" => "Down",
        "left" | "arrowleft" => "Left",
        "right" | "arrowright" => "Right",
        "plus" => "plus",
        "minus" => "minus",
        _ => name,
    };
    kb.lookup_keysym_name(canonical)
}
