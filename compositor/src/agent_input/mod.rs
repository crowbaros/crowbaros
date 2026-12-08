//! The Agent's pointer, keyboard, and clipboard (ADR 0046).
//!
//! Each thread gets a pointer, keyboard state, and clipboard/primary selection
//! of its own, separate from the person's seat. Input reaches an app through
//! that app's one `wl_seat`: Fulcrum tracks per-client wire keyboard and
//! pointer focus so every focus transition emits a true `leave` before `enter`,
//! `foot` always receives `enter` before any key, and no Agent key ever triggers
//! a compositor binding, the summon gesture, or the confirm chord.

use std::{
    sync::Arc,
    time::{Duration, Instant},
};

use fulcrum_sys::xkb::{KeyStroke, Keyboard};
use fulcrum_wire::{Fixed, ObjectId, protocol::wayland::wl_pointer};

use crate::{
    geometry::Rect,
    model::{
        agent_input::{AgentInput, ProcessKey},
        agent_ops::AgentOpReplyTarget,
        ids::{ClientId, SurfaceId},
        shares::UseAuthorization,
    },
};

mod focus_selection;
mod lifecycle;
mod ops;
mod ownership;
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

/// Common target and wait parameters for a pointer op against one window.
pub(crate) struct AgentWindowOp<'a> {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: &'a str,
    pub(crate) window_id: &'a str,
    pub(crate) wait_ms: u64,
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
            .map(|(surface, thread)| (thread.as_str(), crate::model::ids::window_id(*surface)))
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
