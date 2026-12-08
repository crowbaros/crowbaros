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

use fulcrum_sys::xkb::{KeyStroke, Keyboard, Modifiers};
use fulcrum_wire::{Fixed, ObjectId, protocol::wayland::wl_pointer};

use crate::{
    agent_ops::AgentOpReplyTarget, client::ClientId, data_device::SourceId, event_loop::TimerId, geometry::Rect,
    primary_selection::PrimarySourceId, shares::UseAuthorization, surface::SurfaceId,
};

mod focus_selection;
mod lifecycle;
mod ops;
mod pacing;
mod wire_delivery;

use pacing::{glide_points, typing_pace_for};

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
pub(crate) const MAX_WAIT_MS: u64 = 5000;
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

/// Common target and wait parameters for a pointer op against one window.
pub(crate) struct AgentWindowOp<'a> {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: &'a str,
    pub(crate) window_id: &'a str,
    pub(crate) wait_ms: u64,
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

#[cfg(test)]
mod tests {
    use super::{focus_selection::subtract_rect, *};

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
