//! The Agent's pointer, keyboard, and clipboard.
//!
//! Each thread gets a pointer, keyboard state, and clipboard/primary selection
//! of its own, separate from the person's seat. Input reaches an app through
//! that app's one `wl_seat`: Fulcrum tracks per-client wire keyboard and
//! pointer focus so every focus transition emits a true `leave` before `enter`,
//! `foot` always receives `enter` before any key, and no Agent key ever triggers
//! a compositor binding, the summon gesture, or the confirm chord.

use std::time::Duration;

use fulcrum_sys::xkb::KeyStroke;
use fulcrum_wire::{Fixed, ObjectId};

use crate::{
    geometry::Rect,
    model::{
        agent_ops::AgentOpReplyTarget,
        ids::{ClientId, SurfaceId},
        shares::UseAuthorization,
    },
};

mod drag_icons;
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

pub(crate) const PROGRAM_WAIT: Duration = Duration::from_secs(3);
const PERSON_ONLY: (&str, &str) = (
    "person_only",
    "only the person can use this app's windows, and no share changes that",
);
pub(crate) const BUSY: (&str, &str) = ("busy", "another paced input op is already in flight for this thread");
const STEPPED_IN: (&str, &str) = ("stepped_in", "the person stepped in to this window");
const STOPPED: (&str, &str) = ("stopped", "the person stopped the Agent's hands");
const PROGRAM_NOT_TOLD: (&str, &str) = (
    "unavailable",
    "which app this window belongs to could not be told, try again in a moment",
);

/// Common target and wait parameters for a pointer op against one window.
pub(crate) struct AgentWindowOp<'a> {
    pub(crate) reply: AgentOpReplyTarget,
    pub(crate) thread: &'a str,
    pub(crate) window_id: &'a str,
    pub(crate) wait_ms: u64,
}

struct AuthorizedWindow {
    surface: SurfaceId,
    client_id: ClientId,
    rect: Rect,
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
        for pair in pts.windows(2) {
            assert!(pair[0].0 <= pair[1].0);
        }
    }

    #[test]
    fn typing_keeps_a_fast_typists_rate_and_groups_a_long_burst() {
        assert_eq!(typing_pace_for(1), (1, Duration::ZERO));
        assert_eq!(typing_pace_for(40), (1, Duration::from_millis(TEXT_PACE_CHAR_MS)));
        assert_eq!(typing_pace_for(401), (1, Duration::from_millis(TEXT_PACE_CHAR_MS)));
        assert_eq!(typing_pace_for(4096), (3, Duration::from_millis(7)));
    }
}
