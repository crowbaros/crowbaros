//! Fulcrum's self-rendered, unthemed asks and the root helper's socket
//! (ADR 0054, ADR 0055).
//!
//! The root helper connects to `--root-helper-socket`, checked with
//! `SO_PEERCRED` against `--root-helper-uid` (0 in Base). It sends the exact
//! act it will run in its own words: a title, a sentence, and rows of label
//! and value (ADR 0074). Fulcrum draws each in a fixed slot itself, above
//! every surface on the active display, using root-owned system fonts
//! (`text.rs`), never trusting any client buffer or user font, and echoes
//! the act with its answer.
//!
//! A `yes` counts only from a real human `Ctrl+Alt+Enter` confirm chord or a
//! real human pointer click on the Yes button after the ask — and, for a
//! scrolling ask, its end — has been shown unchanged and uncovered for
//! [`ASK_DWELL`] (500 ms). `Escape` or the No button refuses immediately.
//! Nothing from the Agent's pointer, virtual input, or any client counts.
//!
//! Placement splits by who asked. The person's own ask draws at once as a
//! centered overlay on the active display and takes every input until it is
//! answered. A thread's ask draws only over the Agent's surface, while that
//! surface shows: it never brings the surface up, and waits, with the shell
//! told of it for the mark (`asks` event), until the person opens it. It
//! takes the pointer only over the Agent's surface, and the keyboard only
//! when the surface had it; the confirm chord answers it from anywhere. A
//! person's ask that comes while a thread's shows goes first, and the
//! thread's waits again behind it, its half second afresh. A Stop refuses
//! every thread's waiting ask.

use std::time::Duration;

pub use crate::model::ask::{MAX_ASK_PENDING, RootState};
pub use crate::model::ask_act::AskFace;
use crate::{
    geometry::Rect,
    json::quote,
    model::ask::{
        ActiveAsk, AskBody, AskButton, AskCaller, AskChrome, BodyPiece, OwnAsk, PendingAsk, RootHelperConnection,
        RootHelperListener, rect_contains,
    },
    model::ask_act::{AskAct, Sent, root_allowance_words, yolo_words},
    model::yolo::{Recorded, Yolo, YoloDuration},
};

mod authority;
mod input;
mod lifecycle;
mod render;
mod socket;

/// Protocol version spoken on the root helper's ask socket: version 2
/// carries each act in its words (ADR 0074).
pub const VERSION: u32 = 2;
/// Minimum unchanged, uncovered display time before a real yes counts (ADR 0054).
pub const ASK_DWELL: Duration = Duration::from_millis(500);
/// Visual progress repaint interval while the half-second wait is running.
const ASK_PROGRESS_TICK: Duration = Duration::from_millis(50);
/// Longest request frame accepted from the root helper (256 KiB).
pub const MAX_ASK_FRAME: usize = 256 * 1024;
/// Maximum concurrent root helper connections: one for each of the 16
/// callers the root helper serves at once, and one for its link that keeps
/// YOLO mode's record.
pub const MAX_ROOT_CONNECTIONS: usize = 17;
/// Maximum of the person's own asks waiting behind the one shown, across
/// every connection.
pub const MAX_QUEUED_ASKS: usize = 64;
/// Maximum threads' asks waiting for the Agent's surface or behind the one
/// shown, apart from the person's.
pub const MAX_QUEUED_THREAD_ASKS: usize = 32;
/// Maximum length of an ask identifier.
const MAX_ID_BYTES: usize = 128;
/// Logical scroll step per keyboard arrow or wheel tick.
const SCROLL_STEP_LOGICAL: i32 = 36;
/// The hint under the act until its end has been scrolled into view.
const HINT_SCROLL: &str = "Scroll to the bottom to review the entire act before confirming.";
/// The hint during the half-second wait.
const HINT_WAIT: &str = "Review the exact act above. Yes enables after half a second.";
/// The hint once a yes counts.
const HINT_READY: &str = "Press Ctrl+Alt+Enter or click Yes to allow. Press Escape or click No to refuse.";
/// The logical height of one line of the hint.
const HINT_LINE: i32 = 15;
/// Evdev button code for the left pointer button.
const BTN_LEFT: u32 = 0x110;

// Fixed high-contrast unthemed palette for trusted asks (DESIGN.md, ADR 0054).
/// Semi-transparent backdrop scrim over the active display (55% black, premultiplied).
pub const ASK_SCRIM: u32 = 0x8c00_0000;
/// Opaque card ground.
pub const ASK_CARD_BG: u32 = 0xff11_161c;
/// Crisp high-contrast outer card border.
pub const ASK_CARD_BORDER: u32 = 0xfff5_fafc;
/// Top authority stripe (amber/gold, visually distinct from desktop Ice).
pub const ASK_AUTHORITY_STRIPE: u32 = 0xffe8_a838;
const ASK_TITLE_TEXT: u32 = 0xfff5_fafc;
const ASK_SUBTITLE_TEXT: u32 = 0xffb8_c7d4;
/// Recessed canonical act box ground.
pub const ASK_ACT_BG: u32 = 0xff0a_0e12;
const ASK_ACT_BORDER: u32 = 0xff3b_4a58;
const ASK_ACT_TEXT: u32 = 0xffe6_f0f5;
const ASK_HINT_TEXT: u32 = 0xff9f_b2c2;
const ASK_SCROLL_TRACK: u32 = 0xff1b_232c;
const ASK_SCROLL_THUMB: u32 = 0xff6e_8294;
/// No button ground.
pub const ASK_NO_BG: u32 = 0xff22_2b35;
const ASK_NO_HOVER_BG: u32 = 0xff2e_3a47;
const ASK_NO_BORDER: u32 = 0xff5a_6d7e;
const ASK_NO_TEXT: u32 = 0xfff5_fafc;
/// Yes button disabled/waiting ground.
pub const ASK_YES_DISABLED_BG: u32 = 0xff1d_242c;
const ASK_YES_PROGRESS_BG: u32 = 0xff23_5242;
const ASK_YES_DISABLED_BORDER: u32 = 0xff38_4654;
const ASK_YES_DISABLED_TEXT: u32 = 0xff8f_a3b4;
/// Yes button armed/ready ground.
pub const ASK_YES_READY_BG: u32 = 0xff21_8a62;
const ASK_YES_READY_HOVER_BG: u32 = 0xff29_a676;
const ASK_YES_READY_BORDER: u32 = 0xff6b_e0b2;
const ASK_YES_READY_TEXT: u32 = 0xffff_ffff;

/// Test snapshot of the currently active ask card.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskTestState {
    pub id: String,
    /// The thread that asked, or `None` for the person's own ask.
    pub thread: Option<String>,
    /// The root helper's act as Fulcrum echoes it, or `None` for an ask of
    /// Fulcrum's own.
    pub act: Option<String>,
    /// The title, as drawn.
    pub title: String,
    /// The line beneath the title, as drawn.
    pub asked_for: String,
    /// Every piece of the act box, in order, with the face it is set in,
    /// as drawn.
    pub body: Vec<(AskFace, String)>,
    pub ready: bool,
    pub scrollable: bool,
    pub scroll_y: i32,
    pub max_scroll: i32,
    pub card_rect: Rect,
    pub yes_rect: Rect,
    pub no_rect: Rect,
    /// "Allow this thread…", on a thread's ask alone.
    pub allow_rect: Option<Rect>,
    pub act_box_rect: Rect,
    pub output: Option<u64>,
    /// The desktop rectangle the ask darkens and draws in: the whole display
    /// for the person's ask, the Agent's surface for a thread's.
    pub region: Rect,
    /// Where the hint under the act is laid out, every line of it.
    pub hint_rect: Rect,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct AskOutputInfo {
    number: u64,
    origin: (i32, i32),
    logical_size: (i32, i32),
    scale_120: u32,
    /// Where the ask darkens and draws, in the display's own coordinates.
    region: Rect,
}

/// The least of the Agent's surface, on its display, a thread's ask shows
/// in: the narrowest card the layout makes (240), and the height of its
/// header, an act box, a hint of two lines, and the buttons, with margins.
const MIN_THREAD_REGION: (i32, i32) = (240, 300);

/// The row "Allow this thread…" takes on a thread's ask: its button, and the
/// room above it. Where the Agent's surface is too short for it too, the
/// card goes without it; once the act is answered, the thread's header
/// offers the allowance.
const ALLOW_ROW: i32 = 44;
const ALLOW_BUTTON_H: i32 = 30;

/// Longest thread ID Fulcrum takes in an ask.
const MAX_THREAD_ID_BYTES: usize = 64;

/// Whether `thread` is a thread ID as Lever makes them: ASCII letters,
/// digits, `-` and `_`.
fn is_valid_thread_id(thread: &str) -> bool {
    !thread.is_empty()
        && thread.len() <= MAX_THREAD_ID_BYTES
        && thread
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The connection an ask of Fulcrum's own is filed under: never one the
/// root helper holds, so nothing is sent for it.
const OWN_ASK_CONN: u64 = u64::MAX;

/// The ID an ask of Fulcrum's own carries in the tests' snapshot.
const OWN_YOLO_ID: &str = "yolo-mode";
const OWN_ALLOWANCE_ID: &str = "root-allowance";

/// The line beneath the title: who asked.
fn asked_for(own: Option<&OwnAsk>, caller: &AskCaller) -> String {
    match (own, caller) {
        (Some(OwnAsk::YoloMode(_)), _) => "Asked for from the bar".to_string(),
        (Some(OwnAsk::RootAllowance { .. }), _) => "Asked for from the Agent's surface".to_string(),
        (None, AskCaller::Person) => "Asked for by your desktop".to_string(),
        (None, AskCaller::Thread(thread)) => format!("Asked for by the Agent, in thread {thread}"),
    }
}

/// Fulcrum's answer to an ask: the `id` and the exact `act` it was for.
fn decision_reply(id: &str, decision: &str, reason: Option<&str>, act: &Sent) -> String {
    let reason = reason.map_or(String::new(), |reason| format!(",\"reason\":{}", quote(reason)));
    format!(
        "{{\"reply\":\"ask\",\"id\":{},\"decision\":{}{reason},\"act\":{}}}",
        quote(id),
        quote(decision),
        act.json()
    )
}

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use super::*;
    use crate::State;

    #[test]
    fn the_line_beneath_the_title_says_who_asked_in_one_form() {
        let thread = AskCaller::Thread("t-0123456789ab".into());
        assert_eq!(asked_for(None, &AskCaller::Person), "Asked for by your desktop");
        assert_eq!(
            asked_for(None, &thread),
            "Asked for by the Agent, in thread t-0123456789ab"
        );
        assert_eq!(
            asked_for(Some(&OwnAsk::YoloMode(YoloDuration::OneHour)), &AskCaller::Person),
            "Asked for from the bar"
        );
        assert_eq!(
            asked_for(
                Some(&OwnAsk::RootAllowance {
                    thread: "t-0123456789ab".into(),
                    session: 1
                }),
                &AskCaller::Person
            ),
            "Asked for from the Agent's surface"
        );
    }

    #[test]
    fn dwell_threshold_is_strictly_half_a_second() {
        assert_eq!(ASK_DWELL, Duration::from_millis(500));
        let start = Instant::now();
        assert!((start + Duration::from_millis(499)).saturating_duration_since(start) < ASK_DWELL);
        assert!((start + Duration::from_millis(500)).saturating_duration_since(start) >= ASK_DWELL);
    }

    #[test]
    fn ask_palette_ignores_theme_changes() {
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (1280, 800), 60_000);
        state.activate_ask(PendingAsk {
            conn_id: OWN_ASK_CONN,
            id: "theme-test".into(),
            act: AskAct::Own(yolo_words(YoloDuration::OneHour)),
            caller: AskCaller::Person,
            own: Some(OwnAsk::YoloMode(YoloDuration::OneHour)),
        });
        let before_pixels = state.ask_rendered_image().unwrap().1.pixels.clone();
        state.theme_colors = [0xff12_3456, 0xff65_4321, 0xffab_cdef];
        state.rebuild_active_ask_layout_and_render();
        let after_pixels = &state.ask_rendered_image().unwrap().1.pixels;
        assert_eq!(before_pixels, *after_pixels);
        assert!(state.ask_scene_elements(output).is_some());
    }

    #[test]
    fn pressing_yes_before_dwell_completes_never_confirms_on_release() {
        let mut state = State::new().unwrap();
        state.add_output("HEADLESS-1", (1280, 800), 60_000);
        state.activate_ask(PendingAsk {
            conn_id: OWN_ASK_CONN,
            id: "dwell-click".into(),
            act: AskAct::Own(yolo_words(YoloDuration::OneHour)),
            caller: AskCaller::Person,
            own: Some(OwnAsk::YoloMode(YoloDuration::OneHour)),
        });
        let yes = state.asks.active().unwrap().yes_rect_desktop;
        state.pointer = (f64::from(yes.x + yes.width / 2), f64::from(yes.y + yes.height / 2));
        assert!(!state.ask_is_ready(Instant::now()));

        state.ask_pointer_button(BTN_LEFT, true);
        assert_eq!(state.asks.active().unwrap().pressed, None);

        let active = state.asks.active_mut().unwrap();
        active.shown_from = None;
        active.dwell_started = Some(
            Instant::now()
                .checked_sub(ASK_DWELL + Duration::from_millis(10))
                .unwrap(),
        );
        assert!(state.ask_is_ready(Instant::now()));

        state.ask_pointer_button(BTN_LEFT, false);
        assert!(state.asks.active().is_some());
        assert!(!state.shares.yolo_mode());
    }
}
