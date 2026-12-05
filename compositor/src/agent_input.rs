//! The Agent's pointer, keyboard, and clipboard (ADR 0046).
//!
//! Each thread gets a pointer, keyboard state, and clipboard/primary selection
//! of its own, separate from the person's seat. Input reaches an app through
//! that app's one `wl_seat`: Fulcrum tracks per-client wire keyboard and
//! pointer focus so every focus transition emits a true `leave` before `enter`,
//! `foot` always receives `enter` before any key, and no Agent key ever triggers
//! a compositor binding, the summon gesture, or the confirm chord.

use std::{
    collections::{HashMap, VecDeque},
    os::fd::OwnedFd,
    sync::Arc,
    time::{Duration, Instant},
};

use fulcrum_sys::xkb::{KeyStroke, Keyboard, KeymapNames, Modifiers};
use fulcrum_wire::{
    Fixed, ObjectId,
    protocol::wayland::{wl_keyboard, wl_pointer},
};

use crate::{
    State,
    agent_ops::AgentOpReplyTarget,
    client::ClientId,
    control::parse_window_id,
    data_device::SourceId,
    event_loop::{TimerId, TimerKey},
    geometry::Rect,
    primary_selection::PrimarySourceId,
    shares::UseAuthorization,
    surface::SurfaceId,
};

const KEY_LEFTCTRL: u32 = 29;
const KEY_LEFTSHIFT: u32 = 42;
const KEY_LEFTALT: u32 = 56;
const KEY_CAPSLOCK: u32 = 58;
const KEY_RIGHTALT: u32 = 100;
const KEY_LEFTMETA: u32 = 125;

/// XKB standard Lock modifier mask bit for Caps Lock.
const XKB_MOD_LOCK_BIT: u32 = 1 << 1;

/// Maximum UTF-8 bytes accepted in one `input_text` request (serialized frames
/// are bounded by `control::MAX_FRAME`).
const MAX_INPUT_TEXT_BYTES: usize = 2048;
/// Maximum time an input op may wait for the target window to commit a frame.
pub const MAX_WAIT_MS: u64 = 5000;
/// Maximum number of recent Agent input serials kept for selection isolation.
/// Large enough to cover an entire 2048-char `input_text` burst with Shift.
const MAX_AGENT_SERIALS: usize = 16384;
/// Maximum number of recent human input serials kept so human copies are never
/// misattributed to an Agent thread.
const MAX_HUMAN_SERIALS: usize = 2048;
/// Conservative per-stroke wire byte budget for `wl_keyboard.key` +
/// `wl_keyboard.modifiers` events (covers Shift + AltGr + key press/release).
const BYTES_PER_KEY_EVENT: usize = 64;
/// Intermediate motion steps sent during an `input_drag`.
const DRAG_STEPS: i32 = 8;
/// Pacing cadence on a visible workspace (~60 Hz).
const PACE_TICK: Duration = Duration::from_millis(16);
/// Nominal visible pointer glide speed in logical pixels per second.
const GLIDE_SPEED_PX_PER_SEC: f64 = 1200.0;
/// Minimum duration for a visible pointer glide (>= `GLIDE_MIN_DISTANCE_PX`).
const GLIDE_MIN_MS: u64 = 120;
/// Maximum duration for a visible pointer glide across large windows.
const GLIDE_MAX_MS: u64 = 350;
/// Moves shorter than this distance snap immediately with no glide wait.
const GLIDE_MIN_DISTANCE_PX: f64 = 8.0;
/// Nominal visible drag glide speed in logical pixels per second.
const DRAG_SPEED_PX_PER_SEC: f64 = 900.0;
/// Minimum duration for a visible drag path.
const DRAG_MIN_MS: u64 = 150;
/// Maximum duration for a visible drag path.
const DRAG_MAX_MS: u64 = 450;
/// Brief hold after pressing the drag button so apps can call `start_drag`.
const DRAG_HOLD_BEFORE_MOVE: Duration = Duration::from_millis(30);
/// Spacing between consecutive clicks in a visible double or triple click.
const MULTI_CLICK_INTERVAL: Duration = Duration::from_millis(40);
/// Fast typist's per-character pacing interval on a visible workspace (40 chars/s).
const TEXT_PACE_CHAR_MS: u64 = 25;
/// The space between two keys a thread's virtual keyboard presses in a window
/// on screen: the same fast typist's rate as the `text` op.
pub(crate) const VIRTUAL_KEY_PACE: Duration = Duration::from_millis(TEXT_PACE_CHAR_MS);
/// Upper bound on total visible typing duration for very long `input_text` bursts.
const TEXT_PACE_MAX_TOTAL_MS: u64 = 10_000;
/// Minimum per-character pacing interval when scaling down very long bursts.
const TEXT_PACE_MIN_CHAR_MS: u64 = 5;
/// How long Agent input stays held in a window (and its app process) after the
/// person's last key or pointer button there (ADR 0046).
pub const HUMAN_HOLD_DURATION: Duration = Duration::from_secs(2);

/// Identifies an app process for the "person wins" human-input hold (ADR 0046).
/// External processes group by kernel PID so multiple Wayland connections from
/// one process share a hold; in-process test clients group by `ClientId`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum ProcessKey {
    Pid(u32),
    Client(ClientId),
}

/// A key or pointer button the person pressed, by its evdev code.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HumanInput {
    Key(u32),
    Button(u32),
}

/// A keymap a thread's virtual keyboard gave, as libxkbcommon wrote it again
/// into a sealed memfd (`fulcrum_sys::xkb::recompile_keymap`).
pub(crate) struct SealedKeymap {
    pub(crate) id: u64,
    pub(crate) file: OwnedFd,
    pub(crate) size: u32,
}

/// What one virtual key event carries to the core: the device's keymap, its
/// modifiers, and the key, or `None` for a change of modifiers alone.
pub(crate) struct VirtualKey {
    pub(crate) keymap: Arc<SealedKeymap>,
    pub(crate) modifiers: Modifiers,
    pub(crate) key: Option<(u32, bool)>,
}

/// Who currently owns a client's wire `wl_keyboard` or `wl_pointer` focus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum FocusHolder {
    Human,
    Agent(String),
}

/// Per-thread Agent pointer, keyboard, drag, and clipboard state.
#[derive(Default)]
pub(crate) struct AgentThread {
    pub(crate) pointer_window: Option<SurfaceId>,
    pub(crate) pointer_pos: Option<(i32, i32)>,
    pub(crate) drag_press: Option<(SurfaceId, u32)>,
    /// Pointer buttons currently pressed by `pointer_button(pressed)` on a
    /// window (`(toplevel_window, evdev_button)`), so cancellation paths
    /// (`stop_all_agent_input`, `end_turn`, revocation, lock, step-in) always
    /// synthesize the matching `wl_pointer.button(RELEASED)`.
    pub(crate) held_buttons: Vec<(SurfaceId, u32)>,
    /// Keys a thread's virtual keyboard holds down in a window
    /// (`(toplevel_window, evdev_key)`), so the same cancellation paths
    /// release them and no app is left repeating a key.
    pub(crate) held_keys: Vec<(SurfaceId, u32)>,
    /// The window that has this thread's Agent's keyboard, given by
    /// `give_keyboard`, a wlr toplevel handle's `activate`, or a virtual
    /// pointer's press. The thread's virtual keyboards type there.
    pub(crate) keyboard_window: Option<SurfaceId>,
    pub(crate) active_drag: Option<crate::drag::AgentDrag>,
    pub(crate) keyboard: Option<Keyboard>,
    pub(crate) clipboard: Option<SourceId>,
    pub(crate) primary: Option<PrimarySourceId>,
}

/// What a paced pointer glide performs once it reaches its destination.
pub(crate) enum GlideFinish {
    MoveOnly,
    Click {
        button: u32,
        count: u32,
    },
    Scroll {
        dx: i32,
        dy: i32,
    },
    StartDrag {
        button: u32,
        from: (i32, i32),
        to: (i32, i32),
    },
}

/// In-flight paced step sequence for one visible Agent input op.
pub(crate) enum PacedAction {
    PointerGlide {
        points: Vec<(i32, i32)>,
        index: usize,
        finish: GlideFinish,
    },
    MultiClick {
        dest: (i32, i32),
        button: u32,
        remaining: u32,
    },
    Drag {
        button: u32,
        /// Implicitly grabbed surface at press time, so mid-drag human hover
        /// on another window of the same client never diverts motion or release.
        grabbed_surface: SurfaceId,
        /// Offset of the grabbed surface's origin relative to `window_rect` at
        /// press time, so mid-drag window movement never drifts drag coordinates.
        grabbed_offset: (i32, i32),
        points: Vec<(i32, i32)>,
        index: usize,
    },
    TypeText {
        strokes: Vec<KeyStroke>,
        index: usize,
        chunk_size: usize,
        interval: Duration,
    },
}

/// Shared routing and completion metadata for an in-flight paced input op.
#[derive(Clone)]
pub(crate) struct PacedTarget {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    pub(crate) wait_ms: u64,
}

/// An in-flight paced Agent input op running on a visible workspace.
pub(crate) struct PendingPacedOp {
    pub(crate) target: PacedTarget,
    pub(crate) timer: TimerId,
    pub(crate) action: PacedAction,
}

/// An Agent input op waiting for the target window to commit a new frame (or
/// time out) before returning done.
pub(crate) struct PendingInputWait {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: String,
    pub(crate) surface: SurfaceId,
    pub(crate) abort_on_step_in: bool,
    pub(crate) timer: TimerId,
}

pub(crate) struct AgentInput {
    pub(crate) threads: HashMap<String, AgentThread>,
    /// Which thread currently has its hands in a given window toplevel.
    pub(crate) window_owner: HashMap<SurfaceId, String>,
    /// Actual wire `wl_keyboard` focus currently entered on each client.
    pub(crate) client_keyboard_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Actual wire `wl_pointer` focus currently entered on each client.
    pub(crate) client_pointer_focus: HashMap<ClientId, (SurfaceId, FocusHolder)>,
    /// Which side's clipboard/primary selection was last offered to each client.
    pub(crate) client_selection_holder: HashMap<ClientId, FocusHolder>,
    /// Per-process quiet deadlines while the person stepped in with a key or click.
    pub(crate) human_holds: HashMap<ProcessKey, Instant>,
    /// The app process each key or button the person holds down went to, so
    /// its release starts the quiet period there however long it was held.
    human_presses: HashMap<HumanInput, ProcessKey>,
    /// Quiet period duration for human-input holds (defaults to [`HUMAN_HOLD_DURATION`]).
    pub(crate) human_hold_duration: Duration,
    /// Global stop latch set by `Super+Escape` or the shell mark's stop control.
    /// Refuses Agent input across every thread and window while keeping shares intact.
    pub(crate) global_stop: bool,
    /// Recent Wayland serials issued for Agent input events -> thread ID.
    agent_serials: VecDeque<(u32, String)>,
    /// Recent Wayland serials issued for real human input events.
    human_serials: VecDeque<u32>,
    next_wait: u64,
    pub(crate) pending_waits: HashMap<u64, PendingInputWait>,
    next_pace: u64,
    pub(crate) pending_paced: HashMap<u64, PendingPacedOp>,
    /// The virtual keyboard keymap each client's `wl_keyboard`s were last
    /// sent. A client with no entry has the person's keymap.
    pub(crate) client_keymap: HashMap<ClientId, Arc<SealedKeymap>>,
}

impl Default for AgentInput {
    fn default() -> Self {
        Self {
            threads: HashMap::new(),
            window_owner: HashMap::new(),
            client_keyboard_focus: HashMap::new(),
            client_pointer_focus: HashMap::new(),
            client_selection_holder: HashMap::new(),
            human_holds: HashMap::new(),
            human_presses: HashMap::new(),
            human_hold_duration: HUMAN_HOLD_DURATION,
            global_stop: false,
            agent_serials: VecDeque::new(),
            human_serials: VecDeque::new(),
            next_wait: 0,
            pending_waits: HashMap::new(),
            next_pace: 0,
            pending_paced: HashMap::new(),
            client_keymap: HashMap::new(),
        }
    }
}

impl AgentInput {
    pub(crate) fn record_serial(&mut self, serial: u32, thread: &str) {
        if self.agent_serials.len() >= MAX_AGENT_SERIALS {
            self.agent_serials.pop_front();
        }
        self.agent_serials.push_back((serial, thread.to_string()));
    }

    pub(crate) fn record_human_serial(&mut self, serial: u32) {
        if self.human_serials.len() >= MAX_HUMAN_SERIALS {
            self.human_serials.pop_front();
        }
        self.human_serials.push_back(serial);
    }

    pub(crate) fn thread_for_serial(&self, serial: u32) -> Option<&str> {
        self.agent_serials
            .iter()
            .rev()
            .find(|(s, _)| *s == serial)
            .map(|(_, t)| t.as_str())
    }

    pub(crate) fn is_human_serial(&self, serial: u32) -> bool {
        self.human_serials.iter().rev().any(|&s| s == serial)
    }

    /// Prunes expired human holds and returns the set of process keys currently
    /// held by real human input.
    pub(crate) fn active_human_hold_keys(&mut self, now: Instant) -> std::collections::HashSet<ProcessKey> {
        let mut active: std::collections::HashSet<ProcessKey> = self.human_presses.values().copied().collect();
        self.human_holds
            .retain(|pkey, until| active.contains(pkey) || *until > now);
        active.extend(self.human_holds.keys().copied());
        active
    }

    /// Earliest quiet-period expiry among processes that have no key or button
    /// currently held down. Processes with an active press stay held until the
    /// release arrives (which refreshes the deadline and reschedules the timer),
    /// so excluding them avoids re-arming a past deadline in a busy loop.
    pub(crate) fn next_human_hold_expiry(&self) -> Option<Instant> {
        let pressed: std::collections::HashSet<ProcessKey> = self.human_presses.values().copied().collect();
        self.human_holds
            .iter()
            .filter(|(pkey, _)| !pressed.contains(pkey))
            .map(|(_, until)| *until)
            .min()
    }

    /// Deterministic JSON array of windows currently owned by an Agent thread's
    /// pointer: `[{"thread":"t-1","window":"0x2"}]`.
    pub(crate) fn active_uses_json(&self) -> String {
        let mut entries: Vec<(&str, String)> = self
            .window_owner
            .iter()
            .map(|(surface, thread)| (thread.as_str(), crate::control::window_id(*surface)))
            .collect();
        entries.sort();
        let items: Vec<String> = entries
            .into_iter()
            .map(|(thread, window)| {
                format!(
                    r#"{{"thread":{},"window":{}}}"#,
                    crate::json::quote(thread),
                    crate::json::quote(&window)
                )
            })
            .collect();
        format!("[{}]", items.join(","))
    }
}

struct AuthorizedWindow {
    surface: SurfaceId,
    client_id: ClientId,
    rect: Rect,
}

impl State {
    /// Returns the active Agent drag icon surface for `thread`, if any.
    pub(crate) fn agent_drag_icon(&self, thread: &str) -> Option<SurfaceId> {
        self.agent_input
            .threads
            .get(thread)
            .and_then(|st| st.active_drag.as_ref())
            .and_then(|drag| drag.icon)
    }

    /// Returns whether `root` is currently an active Agent drag icon over a
    /// window on the visible workspace.
    pub(crate) fn is_visible_agent_drag_icon(&self, root: SurfaceId) -> bool {
        self.agent_drag_window_for_icon(root)
            .is_some_and(|window| self.window_is_shown(window))
    }

    /// Returns the window an active Agent drag icon rides over, if `root` is one.
    pub(crate) fn agent_drag_window_for_icon(&self, root: SurfaceId) -> Option<SurfaceId> {
        self.agent_input.threads.values().find_map(|st| {
            let drag = st.active_drag.as_ref()?;
            (drag.icon == Some(root)).then_some(drag.window)
        })
    }

    /// Returns active Agent drag icon surfaces shown on `output` so their
    /// frame callbacks are answered alongside the window they ride over.
    pub(crate) fn agent_drag_icons_on_output(&self, output: u64) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                let on_output = self
                    .windows
                    .iter()
                    .find(|w| w.surface == drag.window && self.window_is_shown(w.surface))
                    .is_some_and(|_| self.output_of_window(drag.window) == Some(output));
                on_output.then_some(icon)
            })
            .collect()
    }

    /// Returns active Agent drag icon surfaces belonging to windows on a hidden
    /// `workspace` so off-screen frame passes answer their callbacks too.
    pub(crate) fn agent_drag_icons_on_workspace(&self, workspace: u32) -> Vec<SurfaceId> {
        self.agent_input
            .threads
            .values()
            .filter_map(|st| {
                let drag = st.active_drag.as_ref()?;
                let icon = drag.icon?;
                (self.workspace_of(drag.window) == Some(workspace)).then_some(icon)
            })
            .collect()
    }

    fn claim_window_owner(&mut self, surface: SurfaceId, thread: &str) {
        let prev = self.agent_input.window_owner.insert(surface, thread.to_string());
        if self.window_is_shown(surface) {
            if prev.as_deref() != Some(thread) {
                self.queue_redraw_all();
            }
        } else {
            self.activate_offscreen_window(surface);
        }
    }

    /// Whether `surface` should pace Agent input so the person can follow along.
    /// Returns `false` when the window is off the visible workspace or fully
    /// covered by other mapped windows on screen (out of sight => full speed).
    pub(crate) fn should_pace_window(&self, surface: SurfaceId) -> bool {
        !self.locked() && self.is_window_visibly_on_screen(surface) && !self.is_window_fully_covered(surface)
    }

    /// Whether the lock holds `thread`'s input in `surface`: in every window
    /// but the ones the thread opened, whose work goes on while the desktop
    /// is locked (ADR 0046).
    pub(crate) fn locked_for(&self, thread: &str, surface: SurfaceId) -> bool {
        self.locked() && !self.thread_owns_window(thread, surface)
    }

    /// Returns `true` when every visible on-screen pixel of `surface` is
    /// covered by mapped windows stacked above it on the active workspace.
    pub(crate) fn is_window_fully_covered(&self, surface: SurfaceId) -> bool {
        let showing: Vec<&crate::windows::Window> = self
            .windows
            .iter()
            .filter(|w| self.window_is_shown(w.surface))
            .collect();
        let Some(pos) = showing.iter().position(|w| w.surface == surface) else {
            return true;
        };
        let rect = self.window_rect(showing[pos]);
        if rect.width <= 0 || rect.height <= 0 {
            return true;
        }
        let mut remaining: Vec<Rect> = self
            .outputs
            .iter()
            .filter_map(|o| {
                let clipped = rect.intersection(&o.rect());
                (!clipped.is_empty()).then_some(clipped)
            })
            .collect();
        if remaining.is_empty() {
            return true;
        }
        // In `logical_scene`, `showing` is painted in exact index order (with
        // TOP layers inserted before the topmost fullscreen window, which keeps
        // every window at `j > pos` painted strictly above `showing[pos]`).
        for cover in &showing[pos + 1..] {
            if !self
                .surfaces
                .get(&cover.surface)
                .is_some_and(|s| s.current.content.is_some())
            {
                continue;
            }
            let cover_rect = self.window_rect(cover);
            if cover_rect.is_empty() {
                continue;
            }
            let mut next = Vec::with_capacity(remaining.len());
            for piece in remaining {
                subtract_rect(piece, cover_rect, &mut next);
            }
            remaining = next;
            if remaining.is_empty() {
                return true;
            }
            if remaining.len() > 64 {
                // Keep rectangle subtraction bounded on pathological stacks.
                return false;
            }
        }
        remaining.is_empty()
    }

    /// Determines whether a `set_selection` request from `client_id` with
    /// `serial` belongs to an Agent thread (returning `Some(thread)`) or to the
    /// person (`None`).
    pub(crate) fn agent_thread_for_selection(&self, client_id: ClientId, serial: u32) -> Option<String> {
        if let Some(thread) = self.agent_input.thread_for_serial(serial) {
            return Some(thread.to_string());
        }
        if self.agent_input.is_human_serial(serial) {
            return None;
        }
        if serial == 0 {
            return self.agent_selection_holder_for_client(client_id);
        }
        None
    }

    /// Returns the Agent thread currently owning `client_id`'s offered
    /// clipboard/primary selection, if any.
    pub(crate) fn agent_selection_holder_for_client(&self, client_id: ClientId) -> Option<String> {
        match self.agent_input.client_selection_holder.get(&client_id) {
            Some(FocusHolder::Agent(thread)) => Some(thread.clone()),
            Some(FocusHolder::Human) => None,
            None => match self.agent_input.client_keyboard_focus.get(&client_id) {
                Some((_, FocusHolder::Agent(thread))) => Some(thread.clone()),
                _ => None,
            },
        }
    }

    /// Ensures `client_id` holds the person's clipboard and primary selection
    /// when `client_id` has the person's keyboard focus. If `client_id` does
    /// NOT have the person's keyboard focus (e.g., an exclusive layer holds the
    /// keyboard), clears any prior Agent selection offer without exposing the
    /// person's clipboard to an unfocused client.
    pub(crate) fn ensure_human_selection_offer(&mut self, client_id: ClientId) {
        if self.keyboard_client() != Some(client_id) {
            if matches!(
                self.agent_input.client_selection_holder.remove(&client_id),
                Some(FocusHolder::Agent(_))
            ) {
                self.offer_source_to_client(client_id, None);
                self.offer_primary_source_to_client(client_id, None);
            }
            return;
        }
        if self.agent_input.client_selection_holder.get(&client_id) == Some(&FocusHolder::Human) {
            return;
        }
        self.offer_selection(client_id);
        self.offer_primary_selection(client_id);
        self.agent_input
            .client_selection_holder
            .insert(client_id, FocusHolder::Human);
    }

    /// Ensures `client_id` is currently offered ONLY `thread`'s isolated
    /// clipboard and primary selection (never the person's).
    pub(crate) fn ensure_agent_selection_offer(&mut self, thread: &str, client_id: ClientId) {
        let wanted = FocusHolder::Agent(thread.to_string());
        if self.agent_input.client_selection_holder.get(&client_id) == Some(&wanted) {
            return;
        }
        let (clip, prim) = self
            .agent_input
            .threads
            .get(thread)
            .map(|t| (t.clipboard, t.primary))
            .unwrap_or((None, None));
        self.offer_source_to_client(client_id, clip);
        self.offer_primary_source_to_client(client_id, prim);
        self.agent_input.client_selection_holder.insert(client_id, wanted);
    }

    fn clients_holding_agent_selection(&self, thread: &str) -> Vec<ClientId> {
        let mut clients: Vec<ClientId> = self
            .agent_input
            .client_selection_holder
            .iter()
            .filter(|(_, holder)| matches!(holder, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for (cid, (_, holder)) in &self.agent_input.client_keyboard_focus {
            if matches!(holder, FocusHolder::Agent(t) if t == thread)
                && !matches!(
                    self.agent_input.client_selection_holder.get(cid),
                    Some(FocusHolder::Human)
                )
                && !clients.contains(cid)
            {
                clients.push(*cid);
            }
        }
        clients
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
        for client_id in self.clients_holding_agent_selection(thread) {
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
        for client_id in self.clients_holding_agent_selection(thread) {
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
            for client_id in self.clients_holding_agent_selection(&thread) {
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
            for client_id in self.clients_holding_agent_selection(&thread) {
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
    /// prior Agent keyboard or pointer hold on that same client).
    pub(crate) fn ensure_human_keyboard_focus(&mut self, focus: SurfaceId) {
        let Some(client_id) = self.surfaces.get(&focus).map(|s| s.client) else {
            return;
        };
        // The person's keys are read in the person's keymap, whatever a
        // thread's virtual keyboard last sent this client.
        let keymap_changed = self.ensure_client_keymap(client_id, None);
        if self.agent_input.client_keyboard_focus.get(&client_id) == Some(&(focus, FocusHolder::Human)) {
            self.ensure_human_selection_offer(client_id);
            if keymap_changed {
                let serial = self.next_serial();
                self.agent_input.record_human_serial(serial);
                let modifiers = self.seat.modifiers();
                self.send_keyboard_modifiers(client_id, serial, modifiers);
            }
            return;
        }
        self.leave_client_keyboard(client_id);
        self.offer_selection(client_id);
        self.offer_primary_selection(client_id);
        self.agent_input
            .client_selection_holder
            .insert(client_id, FocusHolder::Human);
        let serial = self.next_serial();
        self.agent_input.record_human_serial(serial);
        for keyboard in self.objects_of(client_id, true) {
            self.send_keyboard_enter(client_id, keyboard, focus, serial);
        }
        self.agent_input
            .client_keyboard_focus
            .insert(client_id, (focus, FocusHolder::Human));
    }

    /// Sends Agent `wl_keyboard.enter` + `modifiers` on a single newly created
    /// `wl_keyboard` object when an Agent thread already holds wire focus on
    /// `client_id`.
    pub(crate) fn send_agent_keyboard_enter_on(
        &mut self,
        thread: &str,
        client_id: ClientId,
        keyboard: u32,
        surface: SurfaceId,
    ) {
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
        let serial = self.next_serial();
        self.agent_input.record_serial(serial, thread);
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

    /// Ensures `client_id` has wire keyboard focus on `surface` for Agent
    /// `thread`, sending a true `leave` if another surface (human or Agent) was
    /// entered on that client and offering ONLY `thread`'s isolated clipboard
    /// and primary selection.
    fn ensure_agent_keyboard_focus(&mut self, thread: &str, client_id: ClientId, surface: SurfaceId) {
        let modifiers = self
            .ensure_agent_keyboard(thread)
            .map(|kb| kb.modifiers())
            .unwrap_or_default();
        self.ensure_agent_keyboard_focus_with(thread, client_id, surface, None, modifiers);
    }

    /// As [`Self::ensure_agent_keyboard_focus`], with the keymap the keys
    /// will be read in: the person's (`None`), or a thread's virtual
    /// keyboard's. Sends the client that keymap first when it has another.
    fn ensure_agent_keyboard_focus_with(
        &mut self,
        thread: &str,
        client_id: ClientId,
        surface: SurfaceId,
        keymap: Option<&Arc<SealedKeymap>>,
        modifiers: Modifiers,
    ) {
        let Some(object) = self.surfaces.get(&surface).map(|s| s.object) else {
            return;
        };
        let keymap_changed = self.ensure_client_keymap(client_id, keymap);
        let wanted = (surface, FocusHolder::Agent(thread.to_string()));
        if self.agent_input.client_keyboard_focus.get(&client_id) == Some(&wanted) {
            self.ensure_agent_selection_offer(thread, client_id);
            if keymap_changed {
                let serial = self.next_serial();
                self.agent_input.record_serial(serial, thread);
                self.send_keyboard_modifiers(client_id, serial, modifiers);
            }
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
        self.agent_input
            .client_selection_holder
            .insert(client_id, FocusHolder::Agent(thread.to_string()));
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

    /// Makes the keymap `client_id`'s `wl_keyboard`s read keys in the
    /// person's (`None`) or a virtual keyboard's. Returns whether it sent one.
    pub(crate) fn ensure_client_keymap(&mut self, client_id: ClientId, keymap: Option<&Arc<SealedKeymap>>) -> bool {
        let current = self.agent_input.client_keymap.get(&client_id).map(|k| k.id);
        if current == keymap.map(|k| k.id) {
            return false;
        }
        let sent = match keymap {
            Some(keymap) => keymap.file.try_clone().ok().map(|file| (file, keymap.size)),
            None => self.seat.keyboard.as_ref().and_then(|keyboard| keyboard.keymap().ok()),
        };
        let Some((file, size)) = sent else {
            return false;
        };
        for keyboard in self.objects_of(client_id, true) {
            let Ok(file) = file.try_clone() else {
                continue;
            };
            if let Some(client) = self.clients.get_mut(&client_id) {
                client.send(
                    keyboard,
                    wl_keyboard::Event::Keymap {
                        format: wl_keyboard::keymap_format::XKB_V1,
                        fd: file,
                        size,
                    },
                );
            }
        }
        match keymap {
            Some(keymap) => {
                self.agent_input.client_keymap.insert(client_id, keymap.clone());
            }
            None => {
                self.agent_input.client_keymap.remove(&client_id);
            }
        }
        true
    }

    fn send_keyboard_modifiers(&mut self, client_id: ClientId, serial: u32, modifiers: Modifiers) {
        for keyboard in self.objects_of(client_id, true) {
            if let Some(client) = self.clients.get_mut(&client_id) {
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
        // A thread's keys in a window that goes leave with it, and so does
        // its virtual keymap.
        let left: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (s, holder))| *s == surface && matches!(holder, FocusHolder::Agent(_)))
            .map(|(cid, _)| *cid)
            .collect();
        self.agent_input.client_keyboard_focus.retain(|_, (s, _)| *s != surface);
        self.agent_input.client_pointer_focus.retain(|_, (s, _)| *s != surface);
        for client_id in left {
            self.ensure_client_keymap(client_id, None);
        }
    }

    /// Overrides the human-input hold quiet period (for tests).
    pub fn set_human_hold_duration(&mut self, duration: Duration) {
        self.agent_input.human_hold_duration = duration;
    }

    /// Gives every client with a window titled `title` the peer process ID
    /// `pid` (for tests: in-process test clients all share the test's own
    /// PID, which Fulcrum groups by connection instead).
    pub fn set_peer_pid_of_window(&mut self, title: &str, pid: u32) {
        let clients: Vec<ClientId> = self
            .windows
            .iter()
            .filter(|w| self.xdg.get(&w.surface).is_some_and(|xdg| xdg.toplevel.title == title))
            .filter_map(|w| self.surfaces.get(&w.surface).map(|s| s.client))
            .collect();
        for id in clients {
            if let Some(client) = self.clients.get_mut(&id) {
                client.pid = Some(pid);
            }
        }
    }

    pub(crate) fn process_key_for_client(&self, client_id: ClientId) -> ProcessKey {
        match self.clients.get(&client_id).and_then(|c| c.pid) {
            Some(pid) if pid > 0 && pid != std::process::id() => ProcessKey::Pid(pid),
            _ => ProcessKey::Client(client_id),
        }
    }

    /// Returns the process key for `surface` if it belongs to a non-Agent app window.
    pub(crate) fn app_surface_process_key(&self, surface: SurfaceId) -> Option<ProcessKey> {
        let root = self.root_of(surface);
        let toplevel = self.toplevel_of(root).unwrap_or(root);
        if !self
            .windows
            .iter()
            .any(|w| w.surface == toplevel && !self.is_agent_window(w.surface))
        {
            return None;
        }
        let client_id = self.surfaces.get(&toplevel).map(|s| s.client)?;
        Some(self.process_key_for_client(client_id))
    }

    /// Returns whether the person currently holds `pkey` via an active key/button
    /// or an unexpired quiet period.
    pub(crate) fn is_process_held_by_human(&mut self, pkey: ProcessKey) -> bool {
        let now = Instant::now();
        // A key or button the person still holds down in this process, by
        // where its press went, not where focus is now.
        if self.agent_input.human_presses.values().any(|held| *held == pkey) {
            let deadline = now + self.agent_input.human_hold_duration;
            self.agent_input.human_holds.insert(pkey, deadline);
            return true;
        }
        if let Some(&until) = self.agent_input.human_holds.get(&pkey) {
            if until > now {
                return true;
            }
            self.agent_input.human_holds.remove(&pkey);
        }
        false
    }

    /// Records the person pressing a key or pointer button in an app window:
    /// stops any in-flight Agent paced input or wait on that app process
    /// immediately, releases Agent ownership there while keeping shares intact,
    /// and holds further Agent input until the quiet period elapses (ADR 0046).
    /// `input` is `None` for a drop at the end of the person's drag, which
    /// holds as a press does.
    pub(crate) fn note_human_window_press(&mut self, surface: SurfaceId, input: Option<HumanInput>) {
        let deadline = Instant::now() + self.agent_input.human_hold_duration;
        let Some(pkey) = self.app_surface_process_key(surface) else {
            if let Some(input) = input {
                self.agent_input.human_presses.remove(&input);
            }
            return;
        };
        if let Some(input) = input {
            self.agent_input.human_presses.insert(input, pkey);
        }
        self.agent_input.human_holds.insert(pkey, deadline);

        let paced_ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| self.app_surface_process_key(p.target.surface) == Some(pkey))
            .map(|(&id, _)| id)
            .collect();
        for id in paced_ids {
            if let Some(pending) = self.agent_input.pending_paced.remove(&id) {
                self.abort_paced_op(pending, Some(("stepped_in", "the person stepped in to this window")));
            }
        }
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| p.abort_on_step_in && self.app_surface_process_key(p.surface) == Some(pkey))
            .map(|(&id, _)| id)
            .collect();
        for id in wait_ids {
            if let Some(pending) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(
                    pending.reply,
                    Err(("stepped_in", "the person stepped in to this window")),
                );
            }
        }
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .filter(|&s| self.app_surface_process_key(s) == Some(pkey))
            .collect();
        for win in owned {
            self.release_window_ownership(win);
        }
        self.reconcile_agent_hold_events();
        self.schedule_human_hold_timer();
    }

    /// Records the person letting go of a key or button: the quiet period
    /// starts again in the process the matching press went to, however long
    /// it was held, wherever focus is now. A release whose press went
    /// elsewhere (such as the Escape that put the Agent's drawer away) holds
    /// nothing.
    pub(crate) fn note_human_release(&mut self, input: HumanInput) {
        if let Some(pkey) = self.agent_input.human_presses.remove(&input) {
            let deadline = Instant::now() + self.agent_input.human_hold_duration;
            self.agent_input.human_holds.insert(pkey, deadline);
            self.schedule_human_hold_timer();
        }
    }

    /// Forgets which processes the person's held buttons went to, when a move
    /// or resize takes them over, and reschedules the hold expiry timer so
    /// `hold(window, 0)` still fires promptly on an idle desktop.
    pub(crate) fn forget_human_button_presses(&mut self) {
        let before = self.agent_input.human_presses.len();
        self.agent_input
            .human_presses
            .retain(|input, _| !matches!(input, HumanInput::Button(_)));
        if self.agent_input.human_presses.len() < before {
            self.schedule_human_hold_timer();
        }
    }

    /// Holds all Agent input across every thread and window immediately while
    /// preserving active shares and allowances (ADR 0046).
    pub(crate) fn stop_all_agent_input(&mut self) {
        let was_stopped = self.agent_input.global_stop;
        self.agent_input.global_stop = true;
        // A Stop refuses every thread's ask, shown or waiting (ADR 0054).
        self.refuse_thread_asks("stopped");
        self.cancel_pending_paced_ops(|_| true, "stopped", "the person stopped the Agent's hands");
        let drag_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| st.active_drag.is_some())
            .map(|(t, _)| t.clone())
            .collect();
        for thread in drag_threads {
            self.cancel_agent_drag(&thread);
        }
        let button_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| !st.held_buttons.is_empty())
            .map(|(t, _)| t.clone())
            .collect();
        for thread in button_threads {
            self.release_held_agent_buttons(&thread, None);
        }
        let key_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| !st.held_keys.is_empty())
            .map(|(t, _)| t.clone())
            .collect();
        for thread in key_threads {
            self.release_held_agent_keys(&thread, None);
        }
        for st in self.agent_input.threads.values_mut() {
            st.drag_press = None;
        }
        let owned: Vec<SurfaceId> = self.agent_input.window_owner.keys().copied().collect();
        for surface in owned {
            self.release_window_ownership(surface);
        }
        self.cancel_pending_input_waits(|_| true, "stopped", "the person stopped the Agent's hands");
        self.clear_all_offscreen_redraws();
        self.queue_redraw_all();
        if !was_stopped {
            self.notify_agent_stop(true);
        }
    }

    /// Triggered by the `Super+Escape` compositor key binding: stops all Agent
    /// input in Fulcrum immediately and notifies the shell to interrupt active
    /// turns in Lever.
    pub(crate) fn trigger_global_stop_from_key(&mut self) {
        self.stop_all_agent_input();
        self.control_event("stop_agent");
    }

    /// Clears the global stop latch on a shell-trusted request (e.g. when the
    /// person sends their next message from the Agent's surface).
    pub(crate) fn resume_agent_input(&mut self) -> Result<(), String> {
        if self.locked() {
            return Err("cannot resume Agent input while locked".into());
        }
        let was_stopped = self.agent_input.global_stop;
        self.agent_input.global_stop = false;
        if was_stopped {
            self.notify_agent_stop(false);
        }
        Ok(())
    }

    /// Cleans up Agent focus tracking when a client disconnects.
    pub(crate) fn agent_input_client_disconnected(&mut self, client_id: ClientId) {
        self.agent_input.client_keyboard_focus.remove(&client_id);
        self.agent_input.client_pointer_focus.remove(&client_id);
        self.agent_input.client_selection_holder.remove(&client_id);
        self.agent_input.client_keymap.remove(&client_id);
        let live_pkeys: std::collections::HashSet<ProcessKey> = self
            .clients
            .keys()
            .copied()
            .filter(|&cid| cid != client_id)
            .map(|cid| self.process_key_for_client(cid))
            .collect();
        self.agent_input.human_holds.retain(|pk, _| live_pkeys.contains(pk));
        self.agent_input.human_presses.retain(|_, pk| live_pkeys.contains(pk));
    }

    /// Releases window ownership and cancels waits when a window closes.
    pub(crate) fn agent_input_window_closed(&mut self, surface: SurfaceId, was_shown: bool) {
        self.offscreen_one_shot.remove(&surface);
        self.cancel_pending_paced_ops(|p| p.target.surface == surface, "not_found", "window closed");
        let mut changed = self.agent_input.window_owner.remove(&surface).is_some();
        self.agent_input_surface_removed(surface);
        let cancel_drag_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(_, st)| st.active_drag.as_ref().is_some_and(|d| d.window == surface))
            .map(|(t, _)| t.clone())
            .collect();
        for thread in cancel_drag_threads {
            self.cancel_agent_drag(&thread);
        }
        for st in self.agent_input.threads.values_mut() {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
                changed = true;
            }
            if st.drag_press.is_some_and(|(orig, _)| orig == surface) {
                st.drag_press = None;
            }
            st.held_buttons.retain(|(win, _)| *win != surface);
            st.held_keys.retain(|(win, _)| *win != surface);
            if st.keyboard_window == Some(surface) {
                st.keyboard_window = None;
            }
        }
        if changed && was_shown {
            self.queue_redraw_all();
        }
        self.cancel_pending_input_waits(|p| p.surface == surface, "not_found", "window closed");
    }

    fn cancel_unauthorized_paced(&mut self, thread_filter: Option<&str>, message: &str) {
        let unauthorized_paced: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter_map(|(&id, p)| {
                if let Some(tid) = thread_filter
                    && p.target.thread != tid
                {
                    return None;
                }
                matches!(
                    self.authorize_window_use(&p.target.thread, p.target.surface),
                    UseAuthorization::Denied
                )
                .then_some(id)
            })
            .collect();
        for id in unauthorized_paced {
            if let Some(pending) = self.agent_input.pending_paced.remove(&id) {
                self.abort_paced_op(pending, Some(("not_shared", message)));
            }
        }
    }

    fn cancel_unauthorized_waits(&mut self, thread_filter: Option<&str>, message: &str) {
        let unauthorized_waits: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter_map(|(&id, p)| {
                if let Some(tid) = thread_filter
                    && p.thread != tid
                {
                    return None;
                }
                matches!(
                    self.authorize_window_use(&p.thread, p.surface),
                    UseAuthorization::Denied
                )
                .then_some(id)
            })
            .collect();
        for id in unauthorized_waits {
            if let Some(pending) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(pending.timer);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(pending.reply, Err(("not_shared", message)));
            }
        }
    }

    /// Reconciles active window owners and pending ops/waits at the end of an
    /// event-loop turn (and on workspace changes): if a window used or waited
    /// on under a `use_display` share moved onto an unshared output or another
    /// workspace, cancels any unauthorized paced ops/waits and clears its
    /// standing outline, drawn pointer, and `Using` mark immediately.
    pub(crate) fn agent_input_reconcile_owners(&mut self) {
        self.reconcile_agent_keyboard_windows();
        if self.agent_input.window_owner.is_empty()
            && self.agent_input.pending_paced.is_empty()
            && self.agent_input.pending_waits.is_empty()
        {
            return;
        }
        if !self.agent_input.pending_paced.is_empty() {
            self.cancel_unauthorized_paced(None, "window left the shared display or workspace");
        }
        if !self.agent_input.window_owner.is_empty() {
            let has_session = self.active_agent_session_id().is_some();
            let to_release: Vec<SurfaceId> = self
                .agent_input
                .window_owner
                .iter()
                .filter_map(|(&surface, thread)| {
                    let still_ok =
                        has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied);
                    (!still_ok).then_some(surface)
                })
                .collect();
            for surface in to_release {
                self.release_window_ownership(surface);
            }
        }
        if !self.agent_input.pending_waits.is_empty() {
            self.cancel_unauthorized_waits(None, "window left the shared display or workspace");
        }
    }

    /// Takes the Agent's keyboard from a window the thread may no longer use,
    /// as when its use share ends. A hold, a stop, or the lock leave it,
    /// since the Agent goes on there afterwards.
    fn reconcile_agent_keyboard_windows(&mut self) {
        let ended: Vec<(String, SurfaceId)> = self
            .agent_input
            .threads
            .iter()
            .filter_map(|(thread, st)| st.keyboard_window.map(|window| (thread.clone(), window)))
            .filter(|(thread, window)| matches!(self.authorize_window_use(thread, *window), UseAuthorization::Denied))
            .collect();
        for (thread, window) in ended {
            self.release_held_agent_keys(&thread, Some(window));
            if let Some(st) = self.agent_input.threads.get_mut(&thread) {
                st.keyboard_window = None;
            }
            self.captures.force_reconcile = true;
        }
    }

    /// Releases windows on a removed display and cancels their paced ops/waits.
    pub(crate) fn agent_input_display_removed(&mut self) {
        if self.active_agent_session_id().is_none() {
            return;
        }
        self.cancel_unauthorized_paced(None, "shared display was removed");
        let to_release: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter_map(|(&surface, thread)| {
                matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied).then_some(surface)
            })
            .collect();
        for surface in to_release {
            self.release_window_ownership(surface);
        }
        self.cancel_unauthorized_waits(None, "shared display was removed");
    }

    /// Releases unauthorized windows and cancels unauthorized paced ops/waits when YOLO mode turns off.
    pub(crate) fn agent_input_yolo_disabled(&mut self) {
        self.cancel_unauthorized_paced(None, "YOLO mode was disabled");
        let has_session = self.active_agent_session_id().is_some();
        let to_release: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter_map(|(&surface, thread)| {
                let still_ok =
                    has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied);
                (!still_ok).then_some(surface)
            })
            .collect();
        for surface in to_release {
            self.release_window_ownership(surface);
        }
        self.cancel_unauthorized_waits(None, "YOLO mode was disabled");
    }

    /// Releases all non-authorized windows owned by `thread` and cancels any
    /// unauthorized pending paced ops/waits (including wait-only ops without
    /// ownership) after share revocation.
    pub(crate) fn agent_input_share_revoked(&mut self, thread: &str) {
        self.cancel_unauthorized_paced(Some(thread), "use share was revoked");
        let has_session = self.active_agent_session_id().is_some();
        let owned: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .iter()
            .filter(|(_, owner)| owner.as_str() == thread)
            .map(|(s, _)| *s)
            .collect();
        for surface in owned {
            let still_ok =
                has_session && !matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied);
            if !still_ok {
                self.release_window_ownership(surface);
            }
        }
        self.cancel_unauthorized_waits(Some(thread), "use share was revoked");
    }

    /// Tears down all Agent state for `thread` when the thread ends.
    pub(crate) fn agent_input_thread_ended(&mut self, thread: &str) {
        self.cancel_pending_paced_ops(|p| p.target.thread == thread, "not_shared", "thread ended");
        self.cancel_agent_drag(thread);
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
        self.release_held_agent_buttons(thread, None);
        self.release_held_agent_keys(thread, None);
        let kb_clients: Vec<ClientId> = self
            .agent_input
            .client_keyboard_focus
            .iter()
            .filter(|(_, (_, h))| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in kb_clients {
            self.leave_client_keyboard(cid);
            // The thread's virtual keymap goes with it.
            self.ensure_client_keymap(cid, None);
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
        self.agent_input.agent_serials.retain(|(_, t)| t != thread);
        let sel_clients: Vec<ClientId> = self
            .agent_input
            .client_selection_holder
            .iter()
            .filter(|(_, h)| matches!(h, FocusHolder::Agent(t) if t == thread))
            .map(|(cid, _)| *cid)
            .collect();
        for cid in sel_clients {
            if self.keyboard_client() == Some(cid) {
                self.ensure_human_selection_offer(cid);
            } else {
                self.agent_input.client_selection_holder.remove(&cid);
            }
        }
        self.cancel_pending_input_waits(|p| p.thread == thread, "not_shared", "thread ended");
    }

    /// Rebinds `from` (`pending:...`) to `thread` on `bind_share`.
    pub(crate) fn agent_input_rebind_thread(&mut self, from: &str, thread: &str) {
        if let Some(st) = self.agent_input.threads.remove(from) {
            if self.agent_input.threads.contains_key(thread) {
                self.cancel_agent_drag(thread);
            }
            if let Some(prev) = self.agent_input.threads.insert(thread.to_string(), st) {
                if let Some(src) = prev.clipboard {
                    self.cancel_source(src);
                }
                if let Some(src) = prev.primary {
                    self.cancel_primary_source(src);
                }
            }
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
        for holder in self.agent_input.client_selection_holder.values_mut() {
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
        for pending in self.agent_input.pending_paced.values_mut() {
            if pending.target.thread == from {
                pending.target.thread = thread.to_string();
            }
        }
    }

    /// Cancels pending Agent waits and paced ops and pauses off-screen
    /// progression when the desktop locks.
    pub(crate) fn agent_input_on_lock(&mut self) {
        let mut affected_hidden: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .chain(self.agent_input.pending_waits.values().map(|p| p.surface))
            .chain(self.agent_input.pending_paced.values().map(|p| p.target.surface))
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        affected_hidden.sort_unstable();
        affected_hidden.dedup();
        // A thread's work in the windows it opened goes on while the desktop
        // is locked; everything in the person's windows is held.
        let owned: std::collections::HashSet<(String, SurfaceId)> = self
            .windows
            .iter()
            .filter_map(|window| window.thread.clone().map(|thread| (thread, window.surface)))
            .collect();
        let is_owned = |thread: &str, surface: SurfaceId| owned.contains(&(thread.to_string(), surface));
        self.clear_all_offscreen_redraws();
        self.cancel_pending_paced_ops(
            |p| !is_owned(&p.target.thread, p.target.surface),
            "locked",
            "the desktop is locked",
        );
        let drag_threads: Vec<String> = self
            .agent_input
            .threads
            .iter()
            .filter(|(t, st)| st.active_drag.as_ref().is_some_and(|drag| !is_owned(t, drag.window)))
            .map(|(t, _)| t.clone())
            .collect();
        for thread in drag_threads {
            self.cancel_agent_drag(&thread);
        }
        let held: Vec<(String, SurfaceId)> = self
            .agent_input
            .threads
            .iter()
            .flat_map(|(t, st)| st.held_buttons.iter().map(move |&(window, _)| (t.clone(), window)))
            .filter(|(t, window)| !is_owned(t, *window))
            .collect();
        for (thread, window) in held {
            self.release_held_agent_buttons(&thread, Some(window));
        }
        let held_keys: Vec<(String, SurfaceId)> = self
            .agent_input
            .threads
            .iter()
            .flat_map(|(t, st)| st.held_keys.iter().map(move |&(window, _)| (t.clone(), window)))
            .filter(|(t, window)| !is_owned(t, *window))
            .collect();
        for (thread, window) in held_keys {
            self.release_held_agent_keys(&thread, Some(window));
        }
        for (thread, st) in self.agent_input.threads.iter_mut() {
            if st.drag_press.is_some_and(|(window, _)| !is_owned(thread, window)) {
                st.drag_press = None;
            }
        }
        self.cancel_pending_input_waits(|p| !is_owned(&p.thread, p.surface), "locked", "the desktop is locked");
        for surface in affected_hidden {
            self.update_outputs_of_window_tree(surface);
        }
        let mut owned_windows: Vec<SurfaceId> = owned.into_iter().map(|(_, surface)| surface).collect();
        owned_windows.sort_unstable();
        for surface in owned_windows {
            self.update_outputs_of_window_tree(surface);
            self.queue_offscreen_redraw_if_pending(surface);
        }
    }

    /// Restores off-screen output membership and resumes any waiting frame
    /// callbacks for hidden-workspace windows still owned by an Agent thread
    /// when the desktop unlocks.
    pub(crate) fn agent_input_on_unlock(&mut self) {
        if self.agent_input.global_stop {
            return;
        }
        let owned_hidden: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        for surface in owned_hidden {
            self.activate_offscreen_window(surface);
        }
    }

    /// Reconciles off-screen frame progression after the person switches
    /// workspace or moves a window across workspaces (#532): active Agent
    /// ownership, paced ops, and waits stay alive across workspace switches,
    /// transitioning seamlessly between full speed off screen and visible
    /// pacing on screen.
    pub(crate) fn agent_input_workspace_changed(&mut self) {
        self.agent_input_reconcile_owners();
        let showing: Vec<u32> = std::iter::once(self.workspace)
            .chain(self.agent_workspaces.visit.map(|visit| visit.workspace))
            .filter(|&workspace| self.workspace_is_showing(workspace))
            .collect();
        for &workspace in &showing {
            self.clear_offscreen_workspace(workspace);
        }
        self.offscreen_one_shot.retain(|&s| {
            !self
                .windows
                .iter()
                .any(|w| w.surface == s && showing.contains(&w.workspace))
        });
        let active_hidden: Vec<SurfaceId> = self
            .agent_input
            .window_owner
            .keys()
            .copied()
            .chain(self.agent_input.pending_waits.values().map(|p| p.surface))
            .chain(self.agent_input.pending_paced.values().map(|p| p.target.surface))
            .filter(|&surface| !self.window_is_shown(surface))
            .collect();
        for surface in active_hidden {
            self.queue_offscreen_redraw_if_pending(surface);
        }
    }

    /// Cancels one pending Wayland `crowbar_agent_op_v1` object when destroyed by its client.
    pub(crate) fn cancel_wayland_op(&mut self, client_id: ClientId, object_id: u32) {
        let wanted = AgentOpReplyTarget::Wayland { client_id, object_id };
        self.forget_queued_give_keyboard(|reply| *reply == wanted);
        let paced_ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| p.target.reply == wanted)
            .map(|(&id, _)| id)
            .collect();
        for id in paced_ids {
            if let Some(p) = self.agent_input.pending_paced.remove(&id) {
                let surface = p.target.surface;
                self.abort_paced_op(p, None);
                self.deactivate_offscreen_window_if_inactive(surface);
            }
        }
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| p.reply == wanted)
            .map(|(&id, _)| id)
            .collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
                self.deactivate_offscreen_window_if_inactive(p.surface);
            }
        }
    }

    /// Cancels all pending Wayland ops owned by `client_id` on client disconnect.
    pub(crate) fn cancel_wayland_ops_for_client(&mut self, client_id: ClientId) {
        self.forget_queued_give_keyboard(
            |reply| matches!(reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if *cid == client_id),
        );
        let paced_ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| matches!(p.target.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .map(|(&id, _)| id)
            .collect();
        for id in paced_ids {
            if let Some(p) = self.agent_input.pending_paced.remove(&id) {
                let surface = p.target.surface;
                self.abort_paced_op(p, None);
                self.deactivate_offscreen_window_if_inactive(surface);
            }
        }
        let wait_ids: Vec<u64> = self
            .agent_input
            .pending_waits
            .iter()
            .filter(|(_, p)| matches!(p.reply, AgentOpReplyTarget::Wayland { client_id: cid, .. } if cid == client_id))
            .map(|(&id, _)| id)
            .collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
                self.deactivate_offscreen_window_if_inactive(p.surface);
            }
        }
    }

    /// Tears down all Agent pointer/keyboard/clipboard state when Lever disconnects
    /// from its Wayland manager socket (and no legacy JSON agent socket remains).
    pub(crate) fn agent_input_all_disconnected(&mut self) {
        let mut hidden_surfaces: Vec<SurfaceId> = self.agent_input.window_owner.keys().copied().collect();
        let paced_ids: Vec<u64> = self.agent_input.pending_paced.keys().copied().collect();
        for id in paced_ids {
            if let Some(p) = self.agent_input.pending_paced.remove(&id) {
                hidden_surfaces.push(p.target.surface);
                self.abort_paced_op(p, None);
            }
        }
        let wait_ids: Vec<u64> = self.agent_input.pending_waits.keys().copied().collect();
        for id in wait_ids {
            if let Some(p) = self.agent_input.pending_waits.remove(&id) {
                self.event_loop.cancel_timer(p.timer);
                hidden_surfaces.push(p.surface);
            }
        }
        let threads: Vec<String> = self.agent_input.threads.keys().cloned().collect();
        for thread in threads {
            self.agent_input_thread_ended(&thread);
        }
        self.agent_input.window_owner.clear();
        self.agent_input.agent_serials.clear();
        self.clear_all_offscreen_redraws();
        hidden_surfaces.sort_unstable();
        hidden_surfaces.dedup();
        for surface in hidden_surfaces {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
    }

    /// Releases any pointer buttons currently held down by `thread` (from
    /// `pointer_button(pressed)`), optionally filtered to a single window, so
    /// cancellation paths never leave a target app with a stuck button.
    fn release_held_agent_buttons(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
        let buttons: Vec<(SurfaceId, u32)> = {
            let Some(st) = self.agent_input.threads.get_mut(thread) else {
                return;
            };
            let mut released = Vec::new();
            st.held_buttons.retain(|&(win, btn)| {
                if window_filter.is_none_or(|target| target == win) {
                    released.push((win, btn));
                    false
                } else {
                    true
                }
            });
            released
        };
        for (win, button) in buttons {
            if let Some(client_id) = self.surfaces.get(&win).map(|s| s.client) {
                self.send_agent_pointer_button(thread, client_id, button, false);
            }
        }
    }

    /// Releases the keys a thread's virtual keyboard holds down, optionally
    /// in one window, as [`Self::release_held_agent_buttons`] does buttons.
    fn release_held_agent_keys(&mut self, thread: &str, window_filter: Option<SurfaceId>) {
        let keys: Vec<(SurfaceId, u32)> = {
            let Some(st) = self.agent_input.threads.get_mut(thread) else {
                return;
            };
            let mut released = Vec::new();
            st.held_keys.retain(|&(win, key)| {
                if window_filter.is_none_or(|target| target == win) {
                    released.push((win, key));
                    false
                } else {
                    true
                }
            });
            released
        };
        for (win, key) in keys {
            let Some(client_id) = self.surfaces.get(&win).map(|s| s.client) else {
                continue;
            };
            let entered = matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if *s == win && t == thread
            );
            if entered {
                self.send_raw_agent_key(thread, client_id, key, false);
            }
        }
    }

    fn release_window_ownership(&mut self, surface: SurfaceId) {
        let Some(thread) = self.agent_input.window_owner.remove(&surface) else {
            return;
        };
        if self
            .agent_input
            .threads
            .get(&thread)
            .is_some_and(|st| st.active_drag.as_ref().is_some_and(|d| d.window == surface))
        {
            self.cancel_agent_drag(&thread);
        }
        self.release_held_agent_buttons(&thread, Some(surface));
        self.release_held_agent_keys(&thread, Some(surface));
        let clear_press = self
            .agent_input
            .threads
            .get(&thread)
            .and_then(|st| st.drag_press)
            .is_some_and(|(orig, _)| {
                let root = self.root_of(orig);
                self.toplevel_of(root).unwrap_or(root) == surface
            });
        if let Some(st) = self.agent_input.threads.get_mut(&thread) {
            if st.pointer_window == Some(surface) {
                st.pointer_window = None;
                st.pointer_pos = None;
            }
            if clear_press {
                st.drag_press = None;
            }
        }
        if let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) {
            if matches!(
                self.agent_input.client_keyboard_focus.get(&client_id),
                Some((s, FocusHolder::Agent(t))) if *s == surface && t == &thread
            ) {
                self.leave_client_keyboard(client_id);
                // The thread's virtual keymap goes with its keys.
                self.ensure_client_keymap(client_id, None);
                // If the person's keyboard focus belongs to this same client, restore it cleanly.
                if let Some(human_focus) = self.seat.keyboard_focus
                    && self.surfaces.get(&human_focus).is_some_and(|s| s.client == client_id)
                {
                    self.ensure_human_keyboard_focus(human_focus);
                }
            }
            if let Some((s, FocusHolder::Agent(t))) = self.agent_input.client_pointer_focus.get(&client_id).cloned() {
                let root = self.root_of(s);
                let top = self.toplevel_of(root).unwrap_or(root);
                if top == surface && t == thread {
                    self.leave_client_pointer(client_id);
                }
            }
            if matches!(
                self.agent_input.client_selection_holder.get(&client_id),
                Some(FocusHolder::Agent(t)) if t == &thread
            ) {
                if self.keyboard_client() == Some(client_id) {
                    self.ensure_human_selection_offer(client_id);
                } else {
                    self.agent_input.client_selection_holder.remove(&client_id);
                }
            }
        }
        if self.window_is_shown(surface) {
            self.queue_redraw_all();
        } else {
            self.deactivate_offscreen_window_if_inactive(surface);
        }
    }

    /// Ends turn-scoped (`once`) use shares for `thread` and releases window
    /// ownership held by `thread`.
    pub(crate) fn end_turn_for_thread(&mut self, thread: &str) {
        self.cancel_pending_paced_ops(|p| p.target.thread == thread, "not_shared", "turn ended");
        self.shares.end_turn_use_shares(thread);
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
    }

    /// Validates authorization, lock state, visibility, display-use rules,
    /// protected surfaces, and single-thread exclusivity for one Agent input op.
    /// Does not claim `window_owner` until `claim_window_owner` is called so a
    /// later validation failure (such as a bad drag endpoint or unknown key)
    /// never leaks window ownership.
    fn validate_authorized_window(
        &mut self,
        thread: &str,
        id_str: &str,
        points: &[(i32, i32)],
        check_human_hold: bool,
    ) -> Result<AuthorizedWindow, (&'static str, String)> {
        if id_str.is_empty() {
            return Err(("invalid_request", "id must be a non-empty window ID string".into()));
        }
        let Some(surface) = parse_window_id(id_str) else {
            return Err(("invalid_request", "invalid window ID".into()));
        };
        if self.locked_for(thread, surface) {
            return Err(("locked", "the desktop is locked".into()));
        }
        if self.agent_input.global_stop {
            return Err(("stopped", "the person stopped the Agent's hands".into()));
        }
        let Some(window_idx) = self
            .windows
            .iter()
            .position(|w| w.surface == surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "no such window".into()));
        };
        let rect = self.window_rect(&self.windows[window_idx]);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area".into()));
        }
        let auth = self.authorize_window_use(thread, surface);
        if auth == UseAuthorization::Denied {
            return Err(("not_shared", "window is not shared for use with this thread".into()));
        }
        let Some(client_id) = self.surfaces.get(&surface).map(|s| s.client) else {
            return Err(("not_found", "window client is gone".into()));
        };
        let pkey = self.process_key_for_client(client_id);
        if check_human_hold && self.is_process_held_by_human(pkey) {
            return Err(("stepped_in", "the person stepped in to this window".into()));
        }
        if let Some(owner) = self.agent_input.window_owner.get(&surface).cloned()
            && owner != thread
        {
            let owner_still_authorized = !self.locked_for(&owner, surface)
                && !matches!(self.authorize_window_use(&owner, surface), UseAuthorization::Denied);
            if owner_still_authorized {
                return Err(("in_use", "another thread is currently using this window".into()));
            }
            self.release_window_ownership(surface);
        }
        for &pt in points {
            self.validate_authorized_point(surface, rect, &auth, pt)?;
        }
        Ok(AuthorizedWindow {
            surface,
            client_id,
            rect,
        })
    }

    /// Validates that window-local point `(x, y)` lies within `rect`, stays on
    /// the shared display (for `use_display`), never hits a protected shell
    /// surface (bar, Agent's surface, ask, lock screen), and (for `use_display`)
    /// is not covered by another app's window.
    fn validate_authorized_point(
        &self,
        surface: SurfaceId,
        rect: Rect,
        auth: &UseAuthorization,
        (x, y): (i32, i32),
    ) -> Result<(), (&'static str, String)> {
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
        if let UseAuthorization::Display(disp_name) = auth {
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
        // out of reach whatever is shared. For a window on a hidden workspace,
        // layers and windows on the *visible* workspace do not cover it; under
        // `use_display`, check occlusion only against windows on `surface`'s
        // own workspace.
        // Locked, only a thread's own window gets here, and nothing of the
        // desktop is on screen: the lock screen does not cover it.
        if self.window_is_shown(surface) && !self.locked() {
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
        } else if matches!(auth, UseAuthorization::Display(_))
            && let Some(workspace) = self.workspace_of(surface)
            && let Some(hit_toplevel) = self.topmost_window_on_workspace_at(workspace, (dx, dy))
            && hit_toplevel != surface
        {
            if self.is_agent_window(hit_toplevel) {
                return Err((
                    "not_shared",
                    "protected shell surfaces cannot be reached by the Agent's pointer".into(),
                ));
            }
            return Err((
                "not_shared",
                "another window covers that point on the shared display".into(),
            ));
        }
        Ok(())
    }

    /// Returns the topmost mapped window on `workspace` whose surface tree (or
    /// mapped popup) hits `point`, matching `logical_scene` stacking order.
    fn topmost_window_on_workspace_at(&self, workspace: u32, point: (i32, i32)) -> Option<SurfaceId> {
        let on_ws: Vec<&crate::windows::Window> = self.windows.iter().filter(|w| w.workspace == workspace).collect();
        for window in on_ws.iter().rev() {
            for popup in self.popups.iter().rev() {
                if !self.xdg.get(popup).is_some_and(|xdg| xdg.mapped)
                    || self.toplevel_of(*popup) != Some(window.surface)
                {
                    continue;
                }
                if let Some(corner) = self.xdg_location_any_workspace(*popup, 0) {
                    let geometry = self.window_geometry(*popup);
                    if self
                        .tree_hit(*popup, (corner.0 - geometry.x, corner.1 - geometry.y), point, 0)
                        .is_some()
                    {
                        return Some(window.surface);
                    }
                }
            }
            let origin = self.window_origin(window);
            if self.tree_hit(window.surface, origin, point, 0).is_some() {
                return Some(window.surface);
            }
        }
        None
    }

    /// Resolves `(x, y)` in window-local logical coordinates to the hit surface
    /// within `window`'s popups or surface tree, returning `(surface, surface_desktop_origin, (sx, sy))`.
    pub(crate) fn hit_window_local(
        &self,
        window: SurfaceId,
        rect: Rect,
        local: (i32, i32),
    ) -> (SurfaceId, (i32, i32), (f64, f64)) {
        let desktop = (rect.x + local.0, rect.y + local.1);
        for popup in self.popups.iter().rev() {
            if !self.xdg.get(popup).is_some_and(|xdg| xdg.mapped) || self.toplevel_of(*popup) != Some(window) {
                continue;
            }
            if let Some(corner) = self.xdg_location_any_workspace(*popup, 0) {
                let geometry = self.window_geometry(*popup);
                let pop_origin = (corner.0 - geometry.x, corner.1 - geometry.y);
                if let Some((hit, hit_origin)) = self.tree_hit(*popup, pop_origin, desktop, 0) {
                    return (
                        hit,
                        hit_origin,
                        (f64::from(desktop.0 - hit_origin.0), f64::from(desktop.1 - hit_origin.1)),
                    );
                }
            }
        }
        let Some(win) = self.windows.iter().find(|w| w.surface == window) else {
            return (window, (rect.x, rect.y), (f64::from(local.0), f64::from(local.1)));
        };
        let origin = self.window_origin(win);
        if let Some((hit, hit_origin)) = self.tree_hit(window, origin, desktop, 0) {
            return (
                hit,
                hit_origin,
                (f64::from(desktop.0 - hit_origin.0), f64::from(desktop.1 - hit_origin.1)),
            );
        }
        (
            window,
            origin,
            (f64::from(desktop.0 - origin.0), f64::from(desktop.1 - origin.1)),
        )
    }

    /// Moves thread's Agent pointer to `(x, y)` in window-local coordinates,
    /// sending `wl_pointer.enter` / `motion` + `frame` without touching the
    /// person's pointer. Returns `(hit_surface, hit_origin)` so drags can keep
    /// Wayland's implicit grab on the pressed surface.
    fn send_agent_pointer_move(
        &mut self,
        thread: &str,
        target: &AuthorizedWindow,
        local: (i32, i32),
    ) -> (SurfaceId, (i32, i32)) {
        let (hit_surface, hit_origin, (sx, sy)) = self.hit_window_local(target.surface, target.rect, local);
        let Some((client_id, object)) = self.surfaces.get(&hit_surface).map(|s| (s.client, s.object)) else {
            return (hit_surface, hit_origin);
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
        let moved = st.pointer_window != Some(target.surface) || st.pointer_pos != Some(local);
        st.pointer_window = Some(target.surface);
        st.pointer_pos = Some(local);
        if moved && self.window_is_shown(target.surface) {
            self.queue_redraw_all();
        }
        (hit_surface, hit_origin)
    }

    /// Restores Agent wire `wl_pointer` focus onto `grabbed_surface` if the
    /// person moved their pointer onto another surface of the same client
    /// during a non-DnD paced drag.
    fn ensure_agent_grabbed_pointer_focus(
        &mut self,
        thread: &str,
        client_id: ClientId,
        grabbed_surface: SurfaceId,
        fx: Fixed,
        fy: Fixed,
    ) -> bool {
        let Some(object) = self
            .surfaces
            .get(&grabbed_surface)
            .filter(|s| s.client == client_id)
            .map(|s| s.object)
        else {
            return false;
        };
        let wanted = (grabbed_surface, FocusHolder::Agent(thread.to_string()));
        if self.agent_input.client_pointer_focus.get(&client_id) != Some(&wanted) {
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
        }
        true
    }

    /// Sends pointer motion during an active Agent drag without leaving the
    /// implicitly grabbed surface (Wayland implicit pointer grab), or drives
    /// `wl_data_device` motion if the app started a DnD drag on this thread.
    fn send_agent_drag_motion(
        &mut self,
        thread: &str,
        target: &AuthorizedWindow,
        grabbed_surface: SurfaceId,
        grabbed_origin: (i32, i32),
        local: (i32, i32),
    ) {
        let time = self.start_time.elapsed().as_millis() as u32;
        let has_dnd = self
            .agent_input
            .threads
            .get(thread)
            .is_some_and(|st| st.active_drag.is_some());
        if has_dnd {
            self.agent_drag_motion(thread, time, local);
        } else {
            let desktop = (target.rect.x + local.0, target.rect.y + local.1);
            let fx = Fixed::from_f64(f64::from(desktop.0 - grabbed_origin.0));
            let fy = Fixed::from_f64(f64::from(desktop.1 - grabbed_origin.1));
            if self.ensure_agent_grabbed_pointer_focus(thread, target.client_id, grabbed_surface, fx, fy) {
                for pointer in self.objects_of(target.client_id, false) {
                    if let Some(client) = self.clients.get_mut(&target.client_id) {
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
        }
        let st = self.agent_input.threads.entry(thread.to_string()).or_default();
        let moved = st.pointer_window != Some(target.surface) || st.pointer_pos != Some(local);
        st.pointer_window = Some(target.surface);
        st.pointer_pos = Some(local);
        if moved && self.window_is_shown(target.surface) {
            self.queue_redraw_all();
        }
    }

    fn send_agent_pointer_button(&mut self, thread: &str, client_id: ClientId, button: u32, pressed: bool) -> u32 {
        if pressed {
            // Ensure pointer-only paste (Edit -> Paste or middle-click) sees only
            // this Agent thread's own clipboard and primary selection, never the person's.
            self.ensure_agent_selection_offer(thread, client_id);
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
        serial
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
        reply: AgentOpReplyTarget,
        thread: &str,
        surface: SurfaceId,
        wait_ms: u64,
        abort_on_step_in: bool,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms == 0 {
            return Some(self.build_input_done_result(thread, surface, false, abort_on_step_in));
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
                reply,
                thread: thread.to_string(),
                surface,
                abort_on_step_in,
                timer,
            },
        );
        if !self.window_is_shown(surface) {
            self.activate_offscreen_window(surface);
        }
        None
    }

    fn build_input_done_result(
        &mut self,
        thread: &str,
        surface: SurfaceId,
        drawn: bool,
        check_human_hold: bool,
    ) -> Result<bool, (&'static str, String)> {
        if self.locked_for(thread, surface) {
            return Err(("locked", "the desktop is locked".into()));
        }
        if self.agent_input.global_stop {
            return Err(("stopped", "the person stopped the Agent's hands".into()));
        }
        if check_human_hold
            && let Some(pkey) = self.app_surface_process_key(surface)
            && self.is_process_held_by_human(pkey)
        {
            return Err(("stepped_in", "the person stepped in to this window".into()));
        }
        let Some(window) = self
            .windows
            .iter()
            .find(|w| w.surface == surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "window closed".into()));
        };
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area".into()));
        }
        if matches!(self.authorize_window_use(thread, surface), UseAuthorization::Denied) {
            return Err((
                "not_shared",
                "window is no longer shared for use with this thread".into(),
            ));
        }
        Ok(drawn)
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
                let result =
                    self.build_input_done_result(&pending.thread, pending.surface, true, pending.abort_on_step_in);
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(
                    pending.reply,
                    result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())),
                );
            }
        }
    }

    /// Event loop timer callback when a wait-for-draw input op times out.
    pub(crate) fn agent_input_wait_timeout(&mut self, wait_id: u64) {
        let Some(pending) = self.agent_input.pending_waits.remove(&wait_id) else {
            return;
        };
        let result = self.build_input_done_result(&pending.thread, pending.surface, false, pending.abort_on_step_in);
        self.deactivate_offscreen_window_if_inactive(pending.surface);
        self.finish_agent_op(
            pending.reply,
            result.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())),
        );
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
                self.deactivate_offscreen_window_if_inactive(pending.surface);
                self.finish_agent_op(pending.reply, Err((code, message)));
            }
        }
    }

    fn send_agent_stroke(&mut self, thread: &str, client_id: ClientId, stroke: KeyStroke) {
        if stroke.level3 {
            self.send_agent_evdev_key(thread, client_id, KEY_RIGHTALT, true);
        }
        if stroke.shift {
            self.send_agent_evdev_key(thread, client_id, KEY_LEFTSHIFT, true);
        }
        self.send_agent_evdev_key(thread, client_id, stroke.evdev, true);
        self.send_agent_evdev_key(thread, client_id, stroke.evdev, false);
        if stroke.shift {
            self.send_agent_evdev_key(thread, client_id, KEY_LEFTSHIFT, false);
        }
        if stroke.level3 {
            self.send_agent_evdev_key(thread, client_id, KEY_RIGHTALT, false);
        }
    }

    fn finish_agent_drag_release(
        &mut self,
        thread: &str,
        target: &AuthorizedWindow,
        grabbed_surface: SurfaceId,
        grabbed_origin: (i32, i32),
        button: u32,
    ) {
        if let Some(st) = self.agent_input.threads.get_mut(thread) {
            st.drag_press = None;
        }
        let had_dnd = self
            .agent_input
            .threads
            .get(thread)
            .is_some_and(|st| st.active_drag.is_some());
        if had_dnd {
            self.drop_agent_drag(thread);
        } else {
            let local = self
                .agent_input
                .threads
                .get(thread)
                .and_then(|st| st.pointer_pos)
                .unwrap_or((0, 0));
            let desktop = (target.rect.x + local.0, target.rect.y + local.1);
            let fx = Fixed::from_f64(f64::from(desktop.0 - grabbed_origin.0));
            let fy = Fixed::from_f64(f64::from(desktop.1 - grabbed_origin.1));
            if self.ensure_agent_grabbed_pointer_focus(thread, target.client_id, grabbed_surface, fx, fy) {
                self.send_agent_pointer_button(thread, target.client_id, button, false);
            }
        }
    }

    fn cancel_pending_paced_ops(&mut self, pred: impl Fn(&PendingPacedOp) -> bool, code: &str, message: &str) {
        let ids: Vec<u64> = self
            .agent_input
            .pending_paced
            .iter()
            .filter(|(_, p)| pred(p))
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            if let Some(pending) = self.agent_input.pending_paced.remove(&id) {
                self.abort_paced_op(pending, Some((code, message)));
            }
        }
    }

    fn abort_paced_op(&mut self, pending: PendingPacedOp, reply: Option<(&str, &str)>) {
        self.event_loop.cancel_timer(pending.timer);
        if let PacedAction::Drag {
            button,
            grabbed_surface,
            grabbed_offset,
            ..
        } = pending.action
        {
            if let Some(st) = self.agent_input.threads.get_mut(&pending.target.thread) {
                st.drag_press = None;
            }
            let had_dnd = self
                .agent_input
                .threads
                .get(&pending.target.thread)
                .is_some_and(|st| st.active_drag.is_some());
            if had_dnd {
                self.cancel_agent_drag(&pending.target.thread);
            } else if let Some(client_id) = self.surfaces.get(&pending.target.surface).map(|s| s.client)
                && self.clients.contains_key(&client_id)
            {
                let local = self
                    .agent_input
                    .threads
                    .get(&pending.target.thread)
                    .and_then(|st| st.pointer_pos)
                    .unwrap_or((0, 0));
                let fx = Fixed::from_f64(f64::from(local.0 - grabbed_offset.0));
                let fy = Fixed::from_f64(f64::from(local.1 - grabbed_offset.1));
                if self.ensure_agent_grabbed_pointer_focus(&pending.target.thread, client_id, grabbed_surface, fx, fy) {
                    self.send_agent_pointer_button(&pending.target.thread, client_id, button, false);
                }
            }
        }
        match (reply, pending.target.reply) {
            (Some((code, message)), _) => self.finish_agent_op(pending.target.reply, Err((code, message))),
            // A virtual event's queue waits on its op, so it hears every end.
            (None, AgentOpReplyTarget::Virtual { .. }) => {
                self.finish_agent_op(pending.target.reply, Err(("unavailable", "the op was cancelled")));
            }
            (None, AgentOpReplyTarget::Wayland { .. }) => {}
        }
    }

    fn schedule_paced_op(&mut self, target: PacedTarget, delay: Duration, action: PacedAction) {
        self.agent_input.next_pace += 1;
        let id = self.agent_input.next_pace;
        let timer = self
            .event_loop
            .set_timer(Instant::now() + delay, TimerKey::AgentInputPace(id));
        self.agent_input
            .pending_paced
            .insert(id, PendingPacedOp { target, timer, action });
    }

    fn check_client_key_budget(
        &self,
        client_id: ClientId,
        keyboard_count: usize,
        strokes: &[KeyStroke],
        caps_locked: bool,
    ) -> bool {
        let estimated_events: usize = strokes
            .iter()
            .map(|s| 2 + usize::from(s.shift) * 2 + usize::from(s.level3) * 2)
            .sum::<usize>()
            + if caps_locked { 2 } else { 0 }
            + 4;
        let estimated_bytes = estimated_events
            .saturating_mul(BYTES_PER_KEY_EVENT)
            .saturating_mul(keyboard_count);
        !self
            .clients
            .get(&client_id)
            .is_some_and(|c| c.conn.waiting().saturating_add(estimated_bytes) > fulcrum_wire::socket::MAX_BYTES_OUT)
    }

    fn glide_start_for(&self, thread: &str, surface: SurfaceId, rect: Rect, dest: (i32, i32)) -> (i32, i32) {
        let clamp = |(x, y): (i32, i32)| {
            (
                x.clamp(0, rect.width.saturating_sub(1)),
                y.clamp(0, rect.height.saturating_sub(1)),
            )
        };
        if let Some(st) = self.agent_input.threads.get(thread)
            && st.pointer_window == Some(surface)
            && let Some(prev) = st.pointer_pos
        {
            return clamp(prev);
        }
        let center = (rect.width / 2, rect.height / 2);
        let dist = f64::hypot(f64::from(dest.0 - center.0), f64::from(dest.1 - center.1));
        if dist >= 24.0 {
            return clamp(center);
        }
        // First click is near the window center: start with a short lead-in so
        // the person still sees the Agent's pointer glide onto the target.
        let offset_x = if dest.0 >= 64 { dest.0 - 64 } else { dest.0 + 64 };
        let offset_y = if dest.1 >= 48 { dest.1 - 48 } else { dest.1 + 48 };
        clamp((offset_x, offset_y))
    }

    fn revalidate_paced_target(
        &mut self,
        paced: &PacedTarget,
    ) -> Result<(AuthorizedWindow, UseAuthorization), (&'static str, &'static str)> {
        if self.locked_for(&paced.thread, paced.surface) {
            return Err(("locked", "the desktop is locked"));
        }
        if self.agent_input.global_stop {
            return Err(("stopped", "the person stopped the Agent's hands"));
        }
        let Some(window) = self
            .windows
            .iter()
            .find(|w| w.surface == paced.surface && !self.is_agent_window(w.surface))
        else {
            return Err(("not_found", "window closed"));
        };
        let rect = self.window_rect(window);
        if rect.width <= 0 || rect.height <= 0 {
            return Err(("not_visible", "window has no visible area"));
        }
        let auth = self.authorize_window_use(&paced.thread, paced.surface);
        if auth == UseAuthorization::Denied {
            return Err(("not_shared", "window is no longer shared for use with this thread"));
        }
        let Some(client_id) = self.surfaces.get(&paced.surface).map(|s| s.client) else {
            return Err(("not_found", "window client is gone"));
        };
        let pkey = self.process_key_for_client(client_id);
        if self.is_process_held_by_human(pkey) {
            return Err(("stepped_in", "the person stepped in to this window"));
        }
        if self.agent_input.window_owner.get(&paced.surface).map(String::as_str) != Some(paced.thread.as_str()) {
            return Err(("in_use", "another thread is currently using this window"));
        }
        Ok((
            AuthorizedWindow {
                surface: paced.surface,
                client_id,
                rect,
            },
            auth,
        ))
    }

    fn finish_paced_op(&mut self, paced: &PacedTarget) {
        if let Some(res) = self.finish_or_wait_input(paced.reply, &paced.thread, paced.surface, paced.wait_ms, true) {
            self.finish_agent_op(paced.reply, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
        }
    }

    fn start_paced_drag_after_arrive(
        &mut self,
        paced: PacedTarget,
        target: &AuthorizedWindow,
        button: u32,
        from: (i32, i32),
        to: (i32, i32),
        pace: bool,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let (grabbed_surface, grabbed_origin) = self.send_agent_pointer_move(&paced.thread, target, from);
        let grabbed_offset = (grabbed_origin.0 - target.rect.x, grabbed_origin.1 - target.rect.y);
        let press_serial = self.send_agent_pointer_button(&paced.thread, target.client_id, button, true);
        if let Some(st) = self.agent_input.threads.get_mut(&paced.thread) {
            st.drag_press = Some((grabbed_surface, press_serial));
        }
        // Always hold briefly after pressing so clients using
        // `wl_data_device.start_drag` can initiate an Agent DnD grab even when
        // the window is out of sight (where the motion burst itself runs at
        // full speed on the first tick).
        let points = if pace {
            glide_points(
                from,
                to,
                DRAG_SPEED_PX_PER_SEC,
                DRAG_MIN_MS,
                DRAG_MAX_MS,
                DRAG_STEPS as usize,
            )
        } else {
            (1..=DRAG_STEPS)
                .map(|step| {
                    let ix = from.0
                        + (((i64::from(to.0) - i64::from(from.0)) * i64::from(step)) / i64::from(DRAG_STEPS)) as i32;
                    let iy = from.1
                        + (((i64::from(to.1) - i64::from(from.1)) * i64::from(step)) / i64::from(DRAG_STEPS)) as i32;
                    (ix, iy)
                })
                .collect()
        };
        self.schedule_paced_op(
            paced,
            DRAG_HOLD_BEFORE_MOVE,
            PacedAction::Drag {
                button,
                grabbed_surface,
                grabbed_offset,
                points,
                index: 0,
            },
        );
        None
    }

    fn complete_glide_finish(
        &mut self,
        paced: PacedTarget,
        target: &AuthorizedWindow,
        auth: &UseAuthorization,
        dest: (i32, i32),
        finish: GlideFinish,
        pace: bool,
    ) {
        match finish {
            GlideFinish::MoveOnly => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let _ = self.send_agent_pointer_move(&paced.thread, target, dest);
                self.finish_paced_op(&paced);
            }
            GlideFinish::Click { button, count } => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let _ = self.send_agent_pointer_move(&paced.thread, target, dest);
                if !pace || count <= 1 {
                    for _ in 0..count {
                        self.send_agent_pointer_button(&paced.thread, target.client_id, button, true);
                        self.send_agent_pointer_button(&paced.thread, target.client_id, button, false);
                    }
                    self.finish_paced_op(&paced);
                } else {
                    self.send_agent_pointer_button(&paced.thread, target.client_id, button, true);
                    self.send_agent_pointer_button(&paced.thread, target.client_id, button, false);
                    self.schedule_paced_op(
                        paced,
                        MULTI_CLICK_INTERVAL,
                        PacedAction::MultiClick {
                            dest,
                            button,
                            remaining: count - 1,
                        },
                    );
                }
            }
            GlideFinish::Scroll { dx, dy } => {
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, auth, dest) {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let _ = self.send_agent_pointer_move(&paced.thread, target, dest);
                self.send_agent_pointer_scroll(target.client_id, dx, dy);
                self.finish_paced_op(&paced);
            }
            GlideFinish::StartDrag { button, from, to } => {
                if let Err((code, msg)) = self
                    .validate_authorized_point(target.surface, target.rect, auth, from)
                    .and_then(|()| self.validate_authorized_point(target.surface, target.rect, auth, to))
                {
                    self.finish_agent_op(paced.reply, Err((code, &msg)));
                    return;
                }
                let reply = paced.reply;
                if let Some(res) = self.start_paced_drag_after_arrive(paced, target, button, from, to, pace) {
                    self.finish_agent_op(reply, res.as_ref().copied().map_err(|(c, m)| (*c, m.as_str())));
                }
            }
        }
    }

    /// Event loop timer callback advancing one step of an in-flight paced Agent
    /// input op, or finishing it immediately if the window moved out of sight.
    pub(crate) fn agent_input_pace_tick(&mut self, pace_id: u64) {
        let Some(mut pending) = self.agent_input.pending_paced.remove(&pace_id) else {
            return;
        };
        let (target, auth) = match self.revalidate_paced_target(&pending.target) {
            Ok(ok) => ok,
            Err((code, msg)) => {
                let surface = pending.target.surface;
                self.abort_paced_op(pending, Some((code, msg)));
                if code == "not_shared" {
                    self.release_window_ownership(surface);
                }
                return;
            }
        };
        let still_paced = self.should_pace_window(pending.target.surface);
        let clamp = |(x, y): (i32, i32)| {
            (
                x.clamp(0, target.rect.width.saturating_sub(1)),
                y.clamp(0, target.rect.height.saturating_sub(1)),
            )
        };
        match &mut pending.action {
            PacedAction::PointerGlide { points, index, .. } => {
                if !still_paced {
                    // Window became fully covered or moved to a hidden workspace
                    // mid-glide: finish immediately at full speed.
                    if let PacedAction::PointerGlide { points, finish, .. } = pending.action
                        && let Some(&dest) = points.last()
                    {
                        self.complete_glide_finish(pending.target, &target, &auth, dest, finish, false);
                    }
                    return;
                }
                // Advance only intermediate glide steps here; the final
                // destination is validated unclamped inside `complete_glide_finish`
                // before moving the pointer to `dest`.
                if *index + 1 < points.len() {
                    let pt = clamp(points[*index]);
                    *index += 1;
                    let _ = self.send_agent_pointer_move(&pending.target.thread, &target, pt);
                    self.schedule_paced_op(pending.target, PACE_TICK, pending.action);
                    return;
                }
                // Glide reached its destination.
                if let PacedAction::PointerGlide { points, finish, .. } = pending.action
                    && let Some(&dest) = points.last()
                {
                    self.complete_glide_finish(pending.target, &target, &auth, dest, finish, true);
                }
            }
            PacedAction::MultiClick {
                dest,
                button,
                remaining,
            } => {
                let pt = *dest;
                if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, &auth, pt) {
                    self.abort_paced_op(pending, Some((code, &msg)));
                    return;
                }
                // Re-enter the Agent's pointer focus in case the person moved
                // their pointer over or off this client between clicks.
                let _ = self.send_agent_pointer_move(&pending.target.thread, &target, pt);
                let btn = *button;
                if !still_paced {
                    for _ in 0..*remaining {
                        self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, true);
                        self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, false);
                    }
                    self.finish_paced_op(&pending.target);
                    return;
                }
                self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, true);
                self.send_agent_pointer_button(&pending.target.thread, target.client_id, btn, false);
                *remaining = remaining.saturating_sub(1);
                if *remaining > 0 {
                    self.schedule_paced_op(pending.target, MULTI_CLICK_INTERVAL, pending.action);
                } else {
                    self.finish_paced_op(&pending.target);
                }
            }
            PacedAction::Drag {
                button,
                grabbed_surface,
                grabbed_offset,
                points,
                index,
            } => {
                let btn = *button;
                let grabbed = *grabbed_surface;
                let origin = (
                    target.rect.x.saturating_add(grabbed_offset.0),
                    target.rect.y.saturating_add(grabbed_offset.1),
                );
                if !still_paced {
                    for &pt in &points[*index..] {
                        if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, &auth, pt)
                        {
                            self.abort_paced_op(pending, Some((code, &msg)));
                            return;
                        }
                        self.send_agent_drag_motion(&pending.target.thread, &target, grabbed, origin, pt);
                    }
                    self.finish_agent_drag_release(&pending.target.thread, &target, grabbed, origin, btn);
                    self.finish_paced_op(&pending.target);
                    return;
                }
                if *index < points.len() {
                    let pt = points[*index];
                    if let Err((code, msg)) = self.validate_authorized_point(target.surface, target.rect, &auth, pt) {
                        self.abort_paced_op(pending, Some((code, &msg)));
                        return;
                    }
                    *index += 1;
                    self.send_agent_drag_motion(&pending.target.thread, &target, grabbed, origin, pt);
                }
                if *index < points.len() {
                    self.schedule_paced_op(pending.target, PACE_TICK, pending.action);
                } else {
                    self.finish_agent_drag_release(&pending.target.thread, &target, grabbed, origin, btn);
                    self.finish_paced_op(&pending.target);
                }
            }
            PacedAction::TypeText {
                strokes,
                index,
                chunk_size,
                interval,
            } => {
                let keyboard_count = self.objects_of(target.client_id, true).len();
                if keyboard_count == 0 {
                    self.abort_paced_op(
                        pending,
                        Some(("unavailable", "target window client has no wl_keyboard")),
                    );
                    return;
                }
                self.ensure_agent_keyboard_focus(&pending.target.thread, target.client_id, target.surface);
                let batch = if !still_paced {
                    &strokes[*index..]
                } else if *index < strokes.len() {
                    let end = (*index + (*chunk_size).max(1)).min(strokes.len());
                    &strokes[*index..end]
                } else {
                    &[]
                };
                if !self.check_client_key_budget(target.client_id, keyboard_count, batch, false) {
                    self.abort_paced_op(
                        pending,
                        Some((
                            "unavailable",
                            "target window client is busy and has not finished reading prior events",
                        )),
                    );
                    return;
                }
                for &stroke in batch {
                    self.send_agent_stroke(&pending.target.thread, target.client_id, stroke);
                }
                *index += batch.len();
                if !still_paced || *index >= strokes.len() {
                    self.finish_paced_op(&pending.target);
                } else {
                    let next_delay = *interval;
                    self.schedule_paced_op(pending.target, next_delay, pending.action);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Shared Agent input ops (called by Wayland `crowbar_agent_ops_v1`)
    // -------------------------------------------------------------------------

    pub(crate) fn agent_input_pointer_move_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        x: i32,
        y: i32,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(x, y)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        if !self.should_pace_window(target.surface) {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let start = self.glide_start_for(thread, target.surface, target.rect, (x, y));
        let points = glide_points(start, (x, y), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if points.len() <= 1 {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            PacedTarget {
                reply,
                thread: thread.to_string(),
                surface: target.surface,
                wait_ms,
            },
            PACE_TICK,
            PacedAction::PointerGlide {
                points,
                index: 0,
                finish: GlideFinish::MoveOnly,
            },
        );
        None
    }

    pub(crate) fn agent_input_pointer_button_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        button: u32,
        pressed: bool,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        let existing_pos = self
            .agent_input
            .threads
            .get(thread)
            .filter(|st| st.pointer_window == Some(target.surface))
            .and_then(|st| st.pointer_pos);
        let pos = existing_pos.unwrap_or((target.rect.width / 2, target.rect.height / 2));
        let auth = self.authorize_window_use(thread, target.surface);
        if let Err(e) = self.validate_authorized_point(target.surface, target.rect, &auth, pos) {
            return Some(Err(e));
        }
        self.claim_window_owner(target.surface, thread);
        let (hit_surface, _) = self.send_agent_pointer_move(thread, &target, pos);
        if pressed {
            let serial = self.send_agent_pointer_button(thread, target.client_id, button, true);
            if let Some(st) = self.agent_input.threads.get_mut(thread) {
                st.drag_press = Some((hit_surface, serial));
                if !st.held_buttons.contains(&(target.surface, button)) {
                    st.held_buttons.push((target.surface, button));
                }
            }
        } else {
            if let Some(st) = self.agent_input.threads.get_mut(thread) {
                st.drag_press = None;
                st.held_buttons
                    .retain(|&(win, btn)| !(win == target.surface && btn == button));
            }
            let had_dnd = self
                .agent_input
                .threads
                .get(thread)
                .is_some_and(|st| st.active_drag.is_some());
            if had_dnd {
                self.drop_agent_drag(thread);
            } else {
                self.send_agent_pointer_button(thread, target.client_id, button, false);
            }
        }
        self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true)
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_input_click_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        (x, y): (i32, i32),
        button: u32,
        count: u32,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if !(1..=3).contains(&count) {
            return Some(Err(("invalid_request", "count must be 1, 2, or 3".into())));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(x, y)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        if !self.should_pace_window(target.surface) {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            for _ in 0..count {
                self.send_agent_pointer_button(thread, target.client_id, button, true);
                self.send_agent_pointer_button(thread, target.client_id, button, false);
            }
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let paced = PacedTarget {
            reply,
            thread: thread.to_string(),
            surface: target.surface,
            wait_ms,
        };
        let start = self.glide_start_for(thread, target.surface, target.rect, (x, y));
        let points = glide_points(start, (x, y), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if points.len() <= 1 {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            self.send_agent_pointer_button(thread, target.client_id, button, true);
            self.send_agent_pointer_button(thread, target.client_id, button, false);
            if count > 1 {
                self.schedule_paced_op(
                    paced,
                    MULTI_CLICK_INTERVAL,
                    PacedAction::MultiClick {
                        dest: (x, y),
                        button,
                        remaining: count - 1,
                    },
                );
                return None;
            }
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            paced,
            PACE_TICK,
            PacedAction::PointerGlide {
                points,
                index: 0,
                finish: GlideFinish::Click { button, count },
            },
        );
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_input_drag_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        (fx, fy): (i32, i32),
        (tx, ty): (i32, i32),
        button: u32,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        // Validate both endpoints before claiming window ownership or delivering any event.
        let target = match self.validate_authorized_window(thread, window_id, &[(fx, fy), (tx, ty)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        let paced = PacedTarget {
            reply,
            thread: thread.to_string(),
            surface: target.surface,
            wait_ms,
        };
        let pace = self.should_pace_window(target.surface);
        if !pace {
            return self.start_paced_drag_after_arrive(paced, &target, button, (fx, fy), (tx, ty), false);
        }
        let start = self.glide_start_for(thread, target.surface, target.rect, (fx, fy));
        let lead_points = glide_points(start, (fx, fy), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if lead_points.len() <= 1 {
            return self.start_paced_drag_after_arrive(paced, &target, button, (fx, fy), (tx, ty), true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            paced,
            PACE_TICK,
            PacedAction::PointerGlide {
                points: lead_points,
                index: 0,
                finish: GlideFinish::StartDrag {
                    button,
                    from: (fx, fy),
                    to: (tx, ty),
                },
            },
        );
        None
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn agent_input_scroll_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        (x, y): (i32, i32),
        dx: i32,
        dy: i32,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if !(-100..=100).contains(&dx) {
            return Some(Err(("invalid_request", "dx must be an integer in -100..=100".into())));
        }
        if !(-100..=100).contains(&dy) {
            return Some(Err(("invalid_request", "dy must be an integer in -100..=100".into())));
        }
        if dx == 0 && dy == 0 {
            return Some(Err(("invalid_request", "scroll requires non-zero dx or dy".into())));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[(x, y)], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, false).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_pointer".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        if !self.should_pace_window(target.surface) {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            self.send_agent_pointer_scroll(target.client_id, dx, dy);
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let start = self.glide_start_for(thread, target.surface, target.rect, (x, y));
        let points = glide_points(start, (x, y), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        if points.len() <= 1 {
            let _ = self.send_agent_pointer_move(thread, &target, (x, y));
            self.send_agent_pointer_scroll(target.client_id, dx, dy);
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        let _ = self.send_agent_pointer_move(thread, &target, start);
        self.schedule_paced_op(
            PacedTarget {
                reply,
                thread: thread.to_string(),
                surface: target.surface,
                wait_ms,
            },
            PACE_TICK,
            PacedAction::PointerGlide {
                points,
                index: 0,
                finish: GlideFinish::Scroll { dx, dy },
            },
        );
        None
    }

    pub(crate) fn agent_input_key_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        key_spec: &str,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if key_spec.trim().is_empty() || key_spec.len() > 128 {
            return Some(Err((
                "invalid_request",
                "key must be a non-empty string (at most 128 bytes)".into(),
            )));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, true).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_keyboard".into(),
            )));
        }
        let (modifiers, main_evdev) = match self.resolve_key_chord(thread, key_spec) {
            Ok(parsed) => parsed,
            Err(err) => return Some(Err(("invalid_request", err))),
        };
        self.claim_window_owner(target.surface, thread);
        self.ensure_agent_keyboard_focus(thread, target.client_id, target.surface);
        for &m in &modifiers {
            self.send_agent_evdev_key(thread, target.client_id, m, true);
        }
        if let Some(evdev) = main_evdev {
            self.send_agent_evdev_key(thread, target.client_id, evdev, true);
            self.send_agent_evdev_key(thread, target.client_id, evdev, false);
        }
        for &m in modifiers.iter().rev() {
            self.send_agent_evdev_key(thread, target.client_id, m, false);
        }
        self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true)
    }

    pub(crate) fn agent_input_text_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        text: &str,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if text.is_empty() {
            return Some(Err(("invalid_request", "text must not be empty".into())));
        }
        if text.len() > MAX_INPUT_TEXT_BYTES {
            return Some(Err((
                "invalid_request",
                format!("text exceeds {MAX_INPUT_TEXT_BYTES} bytes"),
            )));
        }
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        let keyboard_count = self.objects_of(target.client_id, true).len();
        if keyboard_count == 0 {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_keyboard".into(),
            )));
        }
        let mut strokes: Vec<KeyStroke> = Vec::with_capacity(text.len());
        let caps_locked = {
            let Some(kb) = self.ensure_agent_keyboard(thread) else {
                return Some(Err(("unavailable", "no keymap available".into())));
            };
            for ch in text.chars() {
                let Some(stroke) = kb.lookup_char(ch) else {
                    return Some(Err((
                        "invalid_request",
                        format!("character {ch:?} is not available in the active keyboard layout"),
                    )));
                };
                strokes.push(stroke);
            }
            (kb.modifiers().locked & XKB_MOD_LOCK_BIT) != 0
        };
        let pace = self.should_pace_window(target.surface);
        let (chunk_size, interval) = typing_pace_for(strokes.len());
        let initial_len = if pace {
            chunk_size.min(strokes.len())
        } else {
            strokes.len()
        };
        let initial_batch = &strokes[..initial_len];
        if !self.check_client_key_budget(target.client_id, keyboard_count, initial_batch, caps_locked) {
            return Some(Err((
                "unavailable",
                "target window client is busy and has not finished reading prior events".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        self.ensure_agent_keyboard_focus(thread, target.client_id, target.surface);
        if caps_locked {
            self.send_agent_evdev_key(thread, target.client_id, KEY_CAPSLOCK, true);
            self.send_agent_evdev_key(thread, target.client_id, KEY_CAPSLOCK, false);
        }
        if !pace || initial_len >= strokes.len() {
            for stroke in strokes {
                self.send_agent_stroke(thread, target.client_id, stroke);
            }
            return self.finish_or_wait_input(reply, thread, target.surface, wait_ms, true);
        }
        for &stroke in &strokes[..initial_len] {
            self.send_agent_stroke(thread, target.client_id, stroke);
        }
        self.schedule_paced_op(
            PacedTarget {
                reply,
                thread: thread.to_string(),
                surface: target.surface,
                wait_ms,
            },
            interval,
            PacedAction::TypeText {
                strokes,
                index: initial_len,
                chunk_size,
                interval,
            },
        );
        None
    }

    pub(crate) fn agent_input_wait_op(
        &mut self,
        reply: AgentOpReplyTarget,
        thread: &str,
        window_id: &str,
        wait_ms: u64,
    ) -> Option<Result<bool, (&'static str, String)>> {
        if wait_ms > MAX_WAIT_MS {
            return Some(Err(("invalid_request", format!("wait_ms must be 0..={MAX_WAIT_MS}"))));
        }
        let target = match self.validate_authorized_window(thread, window_id, &[], false) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        self.finish_or_wait_input(reply, thread, target.surface, wait_ms, false)
    }

    /// Gives `window_id` the thread's Agent's keyboard (#541): the window a
    /// thread's virtual keyboards type into, and the one a virtual pointer
    /// made with no output moves within. Held to every rule the input ops
    /// are. The person's keyboard does not move.
    pub(crate) fn agent_input_give_keyboard_op(
        &mut self,
        thread: &str,
        window_id: &str,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, true).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_keyboard".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        // The window is entered with the first key, as for Lever's key ops, so
        // a window of the same app the person has keeps its focus till then.
        self.set_agent_keyboard_window(thread, target.surface);
        Some(Ok(false))
    }

    /// Gives `surface` the thread's Agent's keyboard. Keys its virtual
    /// keyboards hold down in another window are let go there first, since
    /// their release will go to this one.
    pub(crate) fn set_agent_keyboard_window(&mut self, thread: &str, surface: SurfaceId) {
        let elsewhere: Vec<SurfaceId> = self
            .agent_input
            .threads
            .get(thread)
            .map(|st| {
                st.held_keys
                    .iter()
                    .map(|&(window, _)| window)
                    .filter(|&window| window != surface)
                    .collect()
            })
            .unwrap_or_default();
        for window in elsewhere {
            self.release_held_agent_keys(thread, Some(window));
        }
        let st = self.agent_input.threads.entry(thread.to_string()).or_default();
        st.keyboard_window = Some(surface);
        self.captures.force_reconcile = true;
    }

    /// Ends the glides of these virtual event queues, when their thread's
    /// socket closes.
    pub(crate) fn cancel_virtual_paced_ops(&mut self, queues: &[u64]) {
        self.cancel_pending_paced_ops(
            |p| matches!(p.target.reply, AgentOpReplyTarget::Virtual { queue } if queues.contains(&queue)),
            "unavailable",
            "thread socket is closed",
        );
    }

    /// Lets go of one key a thread's virtual keyboard holds in a window, when
    /// its release was refused.
    pub(crate) fn force_release_agent_key(&mut self, thread: &str, window: SurfaceId, key: u32) {
        let held = self.agent_input.threads.get_mut(thread).is_some_and(|st| {
            let before = st.held_keys.len();
            st.held_keys.retain(|&held| held != (window, key));
            st.held_keys.len() < before
        });
        let Some(client_id) = self.surfaces.get(&window).map(|s| s.client) else {
            return;
        };
        let entered = matches!(
            self.agent_input.client_keyboard_focus.get(&client_id),
            Some((s, FocusHolder::Agent(t))) if *s == window && t == thread
        );
        if held && entered {
            self.send_raw_agent_key(thread, client_id, key, false);
        }
    }

    /// Lets go of one button the thread's Agent's pointer holds in a window,
    /// when its release was refused.
    pub(crate) fn force_release_agent_button(&mut self, thread: &str, window: SurfaceId, button: u32) {
        let held = self.agent_input.threads.get_mut(thread).is_some_and(|st| {
            let before = st.held_buttons.len();
            st.held_buttons.retain(|&held| held != (window, button));
            if st.drag_press.is_some() && st.held_buttons.is_empty() {
                st.drag_press = None;
            }
            st.held_buttons.len() < before
        });
        if !held {
            return;
        }
        let dragging = self
            .agent_input
            .threads
            .get(thread)
            .is_some_and(|st| st.active_drag.as_ref().is_some_and(|drag| drag.window == window));
        if dragging {
            // The app made a drag-and-drop of the press: the refused
            // release ends it, as the stop and the lock do.
            self.cancel_agent_drag(thread);
            return;
        }
        let Some(client_id) = self.surfaces.get(&window).map(|s| s.client) else {
            return;
        };
        // Only while the thread's pointer is still in that window: once the
        // app's pointer has left it, the leave let go of the button, and a
        // release now would reach whatever window has the pointer.
        let still_in = self
            .agent_input
            .client_pointer_focus
            .get(&client_id)
            .is_some_and(|(surface, holder)| {
                let root = self.root_of(*surface);
                self.toplevel_of(root).unwrap_or(root) == window
                    && matches!(holder, FocusHolder::Agent(t) if t == thread)
            });
        if still_in {
            self.send_agent_pointer_button(thread, client_id, button, false);
        }
    }

    /// Lets go of every key and button the thread's Agent's pointer holds
    /// down, in every window.
    pub(crate) fn release_everything_agent_holds(&mut self, thread: &str) {
        self.release_held_agent_keys(thread, None);
        let buttons: Vec<(SurfaceId, u32)> = self
            .agent_input
            .threads
            .get(thread)
            .map(|st| st.held_buttons.clone())
            .unwrap_or_default();
        for (window, button) in buttons {
            self.force_release_agent_button(thread, window, button);
        }
        self.cancel_agent_drag(thread);
        if let Some(st) = self.agent_input.threads.get_mut(thread) {
            st.drag_press = None;
        }
    }

    /// One key, or one change of modifiers, from a thread's virtual keyboard
    /// into `window_id` (#541), read in that keyboard's own keymap. Held to
    /// every rule the input ops are, and never one of Fulcrum's bindings: it
    /// goes to the window or nowhere.
    pub(crate) fn agent_input_virtual_key_op(
        &mut self,
        thread: &str,
        window_id: &str,
        key: &VirtualKey,
    ) -> Option<Result<bool, (&'static str, String)>> {
        let target = match self.validate_authorized_window(thread, window_id, &[], true) {
            Ok(t) => t,
            Err(e) => return Some(Err(e)),
        };
        if self.objects_of(target.client_id, true).is_empty() {
            return Some(Err((
                "unavailable",
                "target window client has not bound wl_keyboard".into(),
            )));
        }
        if let Some((evdev, false)) = key.key {
            let held = self
                .agent_input
                .threads
                .get(thread)
                .is_some_and(|st| st.held_keys.contains(&(target.surface, evdev)));
            if !held {
                return Some(Err(("invalid_request", "that key is not held in this window".into())));
            }
        }
        let sends_keymap = self.agent_input.client_keymap.get(&target.client_id).map(|k| k.id) != Some(key.keymap.id);
        let keyboards = self.objects_of(target.client_id, true).len();
        if sends_keymap && self.may_hold_descriptors(target.client_id, keyboards).is_err() {
            return Some(Err((
                "unavailable",
                "target window client has not read the descriptors it was sent".into(),
            )));
        }
        self.claim_window_owner(target.surface, thread);
        self.ensure_agent_keyboard_focus_with(
            thread,
            target.client_id,
            target.surface,
            Some(&key.keymap),
            key.modifiers,
        );
        match key.key {
            Some((evdev, pressed)) => {
                // The device's modifiers go with each key, so one change of
                // them that was dropped is put right by the next key.
                let serial = self.next_serial();
                self.agent_input.record_serial(serial, thread);
                self.send_keyboard_modifiers(target.client_id, serial, key.modifiers);
                self.send_raw_agent_key(thread, target.client_id, evdev, pressed);
                if let Some(st) = self.agent_input.threads.get_mut(thread) {
                    if pressed {
                        if !st.held_keys.contains(&(target.surface, evdev)) {
                            st.held_keys.push((target.surface, evdev));
                        }
                    } else {
                        st.held_keys.retain(|&held| held != (target.surface, evdev));
                    }
                }
            }
            None => {
                let serial = self.next_serial();
                self.agent_input.record_serial(serial, thread);
                self.send_keyboard_modifiers(target.client_id, serial, key.modifiers);
            }
        }
        Some(Ok(false))
    }

    /// Sends one key event as it came from a virtual keyboard, whose own
    /// keymap the client was sent, with no state of Fulcrum's in between.
    fn send_raw_agent_key(&mut self, thread: &str, client_id: ClientId, evdev: u32, pressed: bool) {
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
            }
        }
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
        // When modifiers are explicitly present (e.g. `Ctrl+A`), resolve single
        // ASCII letters in lowercase so `Ctrl+A` does not implicitly add Shift
        // unless `Shift` was named in the chord (`Ctrl+Shift+A`).
        let normalized_letter;
        let lookup_name =
            if !modifiers.is_empty() && main_name.len() == 1 && main_name.as_bytes()[0].is_ascii_uppercase() {
                normalized_letter = main_name.to_ascii_lowercase();
                normalized_letter.as_str()
            } else {
                main_name
            };
        let stroke =
            resolve_named_key(kb, lookup_name).ok_or_else(|| format!("unknown key {main_name:?} in {spec:?}"))?;
        if stroke.level3 && !modifiers.contains(&KEY_RIGHTALT) {
            modifiers.push(KEY_RIGHTALT);
        }
        if stroke.shift && !modifiers.contains(&KEY_LEFTSHIFT) {
            modifiers.push(KEY_LEFTSHIFT);
        }
        Ok((modifiers, Some(stroke.evdev)))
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

/// Computes `(chunk_size, interval)` for a visible-workspace `input_text`
/// burst: nominally 1 char every 25 ms (40 chars/s), smoothly scaled down above
/// 401 chars and batched in small chunks above 2,001 chars so total pacing time
/// is strictly capped at 10 seconds even up to `MAX_INPUT_TEXT_BYTES`.
fn typing_pace_for(char_count: usize) -> (usize, Duration) {
    if char_count <= 1 {
        return (1, Duration::ZERO);
    }
    let gaps = (char_count - 1) as u64;
    if gaps.saturating_mul(TEXT_PACE_CHAR_MS) <= TEXT_PACE_MAX_TOTAL_MS {
        return (1, Duration::from_millis(TEXT_PACE_CHAR_MS));
    }
    let max_gaps = (TEXT_PACE_MAX_TOTAL_MS / TEXT_PACE_MIN_CHAR_MS).max(1);
    let chunk_size = if gaps <= max_gaps {
        1
    } else {
        char_count.div_ceil((max_gaps + 1) as usize)
    };
    let chunks = char_count.div_ceil(chunk_size);
    if chunks <= 1 {
        return (chunk_size, Duration::ZERO);
    }
    let chunk_gaps = (chunks - 1) as u64;
    let ms = (TEXT_PACE_MAX_TOTAL_MS / chunk_gaps).clamp(TEXT_PACE_MIN_CHAR_MS, TEXT_PACE_CHAR_MS);
    (chunk_size, Duration::from_millis(ms))
}

/// Computes smoothstep-eased intermediate points from `from` to `to` at `~60 Hz`.
/// Returns a single-element `[to]` when `min_steps == 0` and the move is shorter
/// than [`GLIDE_MIN_DISTANCE_PX`].
fn glide_points(
    from: (i32, i32),
    to: (i32, i32),
    speed_px_s: f64,
    min_ms: u64,
    max_ms: u64,
    min_steps: usize,
) -> Vec<(i32, i32)> {
    let dx = f64::from(to.0 - from.0);
    let dy = f64::from(to.1 - from.1);
    let dist = dx.hypot(dy);
    if min_steps == 0 && dist < GLIDE_MIN_DISTANCE_PX {
        return vec![to];
    }
    let ms = ((dist / speed_px_s) * 1000.0).round() as u64;
    let clamped_ms = ms.clamp(min_ms, max_ms);
    let steps = ((clamped_ms as f64 / PACE_TICK.as_millis() as f64).round() as usize)
        .max(min_steps)
        .max(2);
    let mut pts = Vec::with_capacity(steps);
    for i in 1..=steps {
        if i == steps {
            pts.push(to);
        } else {
            let u = i as f64 / steps as f64;
            let t = u * u * (3.0 - 2.0 * u);
            let px = (f64::from(from.0) + dx * t).round() as i32;
            let py = (f64::from(from.1) + dy * t).round() as i32;
            pts.push((px, py));
        }
    }
    pts
}

/// Subtracts `cover` from `piece`, appending up to four non-overlapping
/// remaining sub-rectangles to `out`.
fn subtract_rect(piece: Rect, cover: Rect, out: &mut Vec<Rect>) {
    let inter = piece.intersection(&cover);
    if inter.is_empty() {
        out.push(piece);
        return;
    }
    let px2 = piece.x.saturating_add(piece.width);
    let py2 = piece.y.saturating_add(piece.height);
    let ix2 = inter.x.saturating_add(inter.width);
    let iy2 = inter.y.saturating_add(inter.height);
    // Top strip
    if inter.y > piece.y {
        out.push(Rect::new(piece.x, piece.y, piece.width, inter.y - piece.y));
    }
    // Bottom strip
    if iy2 < py2 {
        out.push(Rect::new(piece.x, iy2, piece.width, py2 - iy2));
    }
    // Left strip
    if inter.x > piece.x {
        out.push(Rect::new(piece.x, inter.y, inter.x - piece.x, inter.height));
    }
    // Right strip
    if ix2 < px2 {
        out.push(Rect::new(ix2, inter.y, px2 - ix2, inter.height));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn glide_points_snaps_short_moves_and_eases_longer_moves() {
        assert_eq!(
            glide_points(
                (10, 10),
                (14, 12),
                GLIDE_SPEED_PX_PER_SEC,
                GLIDE_MIN_MS,
                GLIDE_MAX_MS,
                0
            ),
            vec![(14, 12)]
        );
        let pts = glide_points((0, 0), (300, 0), GLIDE_SPEED_PX_PER_SEC, GLIDE_MIN_MS, GLIDE_MAX_MS, 0);
        assert!(pts.len() >= 8, "expected smoothstep path, got {} points", pts.len());
        assert_eq!(*pts.last().unwrap(), (300, 0));
        // Smoothstep monotonicity.
        for pair in pts.windows(2) {
            assert!(pair[0].0 <= pair[1].0);
        }
    }

    #[test]
    fn typing_interval_stays_at_fast_typist_rate_and_caps_long_bursts() {
        assert_eq!(typing_pace_for(1), (1, Duration::ZERO));
        assert_eq!(typing_pace_for(40), (1, Duration::from_millis(TEXT_PACE_CHAR_MS)));
        assert_eq!(typing_pace_for(401), (1, Duration::from_millis(TEXT_PACE_CHAR_MS)));
        for count in [500usize, 2000, 2001, 2002, 3500, 4000, 4096] {
            let (chunk, interval) = typing_pace_for(count);
            assert!(chunk >= 1);
            assert!(interval >= Duration::from_millis(TEXT_PACE_MIN_CHAR_MS));
            let chunks = count.div_ceil(chunk);
            let total_ms = interval.as_millis() as u64 * (chunks.saturating_sub(1) as u64);
            assert!(
                total_ms <= TEXT_PACE_MAX_TOTAL_MS,
                "count={count} chunk={chunk} interval={interval:?} total_ms={total_ms} exceeds cap"
            );
        }
    }

    #[test]
    fn subtract_rect_handles_partial_and_full_occlusion() {
        let win = Rect::new(100, 100, 200, 150);
        let mut out = Vec::new();
        subtract_rect(win, Rect::new(0, 0, 1000, 1000), &mut out);
        assert!(out.is_empty(), "fully covered rect must leave nothing");

        subtract_rect(win, Rect::new(150, 100, 200, 150), &mut out);
        assert_eq!(out, vec![Rect::new(100, 100, 50, 150)]);
    }
}
