//! Fulcrum's self-rendered asks and the root helper's socket.
//!
//! The root helper connects to `--root-helper-socket`, checked with
//! `SO_PEERCRED` against `--root-helper-uid` (0 in Base). It sends the exact
//! act it will run in its own words: a title, a sentence, and rows of label
//! and value. Fulcrum draws each in a fixed slot itself, above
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
//! every thread's waiting ask. The ask for a microphone in a thread's
//! recording is Fulcrum's own and waits as a thread's.

use std::time::Duration;

pub use crate::model::ask::{MAX_ASK_PENDING, RootState};
pub use crate::model::ask_act::AskFace;
use crate::{
    geometry::Rect,
    json::quote,
    model::ask::{ActiveAsk, AskButton, AskCaller, OwnAsk, PendingAsk, RootHelperConnection, RootHelperListener},
    model::ask_act::{AskAct, Sent, root_allowance_words, yolo_words},
    model::yolo::{Recorded, Yolo, YoloDuration},
};
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
pub use identity_check::IdentityCheckTestState;

mod authority;
mod identity_check;
mod input;
mod lifecycle;
mod look;
mod render;
mod socket;

/// Protocol version spoken on the root helper's ask socket: version 2
/// carries each act in its words.
pub const VERSION: u32 = 2;
/// Minimum unchanged, uncovered display time before a real yes counts.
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
/// Evdev button code for the left pointer button.
const BTN_LEFT: u32 = 0x110;

/// What dims a display, or the Agent's surface, behind an ask.
pub const ASK_SCRIM: u32 = look::colour::SCRIM;
/// The dark card's ground.
pub const ASK_CARD_BG: u32 = look::DARK.card;
/// The dark card's edge.
pub const ASK_CARD_EDGE: u32 = look::DARK.edge;
/// The authority mark across the head of the card.
pub const ASK_AUTHORITY_MARK: u32 = look::colour::AMBER;
/// The ground of an act's rows on a dark card.
pub const ASK_ROWS_BG: u32 = look::DARK.rows;
/// The room around the card its shadow takes, in logical pixels: the card's
/// image is this much larger on every side.
pub const ASK_SHADOW: i32 = look::SHADOW;

/// Test snapshot of the currently active ask card.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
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
    /// "N more waiting", as drawn, while asks wait behind this one.
    pub count: Option<String>,
    /// Whether the ask turns asks off, and so carries the heavier weight.
    pub heavy: bool,
    /// Every piece of the act, in order, with the face it is set in, as
    /// drawn.
    pub body: Vec<(AskFace, String)>,
    /// Every text the card shows now, where it shows on the desktop.
    pub texts: Vec<AskText>,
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
}

/// One text on the card, for tests: what it is and says, where it shows on
/// the desktop in logical pixels, its type size, and whether it scrolls
/// with the act.
#[cfg(any(test, feature = "test-support"))]
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq)]
pub struct AskText {
    pub face: AskFace,
    pub text: String,
    pub rect: Rect,
    pub font_size: f32,
    pub scrolls: bool,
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
/// header, an act box, and the buttons, with margins.
const MIN_THREAD_REGION: (i32, i32) = (240, 300);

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
const OWN_MICROPHONE_ID: &str = "microphone";

/// The line beneath the title: who asked, naming a thread by `title` and
/// its ID where the shell has told Fulcrum its title.
fn asked_for(own: Option<&OwnAsk>, caller: &AskCaller, title: Option<&str>) -> String {
    match (own, caller, title) {
        (Some(OwnAsk::YoloMode(_)), ..) => "Asked for from the bar".to_string(),
        (Some(OwnAsk::RootAllowance { .. }), ..) => "Asked for from the Agent's surface".to_string(),
        (_, AskCaller::Person, _) => "Asked for by your desktop".to_string(),
        (_, AskCaller::Thread(thread), Some(title)) => {
            format!("Asked for by the Agent, in thread \u{201c}{title}\u{201d} \u{b7} {thread}")
        }
        (_, AskCaller::Thread(thread), None) => format!("Asked for by the Agent, in thread {thread}"),
    }
}

/// The longest thread title Fulcrum takes, in characters: the longest
/// Lever takes, which is a person's own name for a thread.
const MAX_THREAD_TITLE_CHARS: usize = 200;

/// A thread's title as the card sets it: its runs of white space made one
/// space, its curly double quotes made straight, so only the card's own
/// quotes are curly. Empty for no title, and `None` for one too long.
fn thread_title_words(title: &str) -> Option<String> {
    let words = title
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(['\u{201c}', '\u{201d}'], "\"");
    (words.chars().count() <= MAX_THREAD_TITLE_CHARS).then_some(words)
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
        assert_eq!(asked_for(None, &AskCaller::Person, None), "Asked for by your desktop");
        assert_eq!(
            asked_for(None, &thread, None),
            "Asked for by the Agent, in thread t-0123456789ab"
        );
        assert_eq!(
            asked_for(None, &thread, Some("Set up the printer")),
            "Asked for by the Agent, in thread \u{201c}Set up the printer\u{201d} \u{b7} t-0123456789ab"
        );
        assert_eq!(
            asked_for(Some(&OwnAsk::YoloMode(YoloDuration::OneHour)), &AskCaller::Person, None),
            "Asked for from the bar"
        );
        assert_eq!(
            asked_for(
                Some(&OwnAsk::RootAllowance {
                    thread: "t-0123456789ab".into(),
                    session: 1
                }),
                &AskCaller::Person,
                Some("Set up the printer")
            ),
            "Asked for from the Agent's surface"
        );
    }

    #[test]
    fn a_thread_title_is_set_in_one_line_with_straight_quotes_and_no_longer_than_lever_writes() {
        assert_eq!(
            thread_title_words("  Set up\tthe \u{201c}printer\u{201d}\n").as_deref(),
            Some("Set up the \"printer\"")
        );
        assert_eq!(thread_title_words(" ").as_deref(), Some(""));
        assert!(thread_title_words(&"a".repeat(MAX_THREAD_TITLE_CHARS)).is_some());
        assert_eq!(thread_title_words(&"a".repeat(MAX_THREAD_TITLE_CHARS + 1)), None);
    }

    #[test]
    fn dwell_threshold_is_strictly_half_a_second() {
        let mut state = State::new().unwrap();
        state.add_output("HEADLESS-1", (1280, 800), 60_000);
        state.raise_yolo_mode_ask(YoloDuration::OneHour).unwrap();
        let start = Instant::now();
        let active = state.asks.active_mut().unwrap();
        active.shown_from = None;
        active.dwell_started = Some(start);
        assert!(!state.ask_is_ready(start + Duration::from_millis(499)));
        assert!(state.ask_is_ready(start + Duration::from_millis(500)));
    }

    #[test]
    fn the_yolo_question_uses_system_colours_at_each_scale_and_keeps_its_geometry() {
        for (size, scale) in [((1280, 800), 120), ((480, 600), 240), ((900, 720), 180)] {
            let mut state = State::new().unwrap();
            let output = state.add_output("HEADLESS-1", size, 60_000);
            state.set_output_scale(output, scale).unwrap();
            let mut first = None;
            for (canvas, card) in [
                (0xfffa_fafa, 0xfff7_f8fb),
                (0xffde_ff84, 0xfff7_f8fb),
                (0xff11_1111, 0xff1c_1c1c),
                (0xff08_0d12, 0xff10_161c),
            ] {
                state.set_theme_colors([0xff00_ff00, 0xffff_0000, canvas]);
                state.raise_yolo_mode_ask(YoloDuration::OneHour).unwrap();
                let active = state.asks.active().unwrap();
                let geometry = (
                    active.card_rect_local,
                    active.yes_rect_desktop,
                    active.no_rect_desktop,
                    active.max_scroll,
                );
                assert_eq!(*first.get_or_insert(geometry), geometry);
                let (_, image) = state.ask_rendered_image().unwrap();
                assert!(image.pixels.contains(&ASK_AUTHORITY_MARK));
                let layout = active.card.as_ref().unwrap();
                if scale == 120 && !layout.head_scrolls {
                    let x = ASK_SHADOW + layout.authority.x + layout.authority.width / 2;
                    let y = ASK_SHADOW + layout.authority.y;
                    let rim = image.pixel(x, y).unwrap();
                    let header = image.pixel(x, y - 2).unwrap();
                    assert!(
                        crate::image::contrast(rim, header) >= 3.0,
                        "{rim:#x} against {header:#x}"
                    );
                    assert_eq!(image.pixel(x, y + 2), Some(ASK_AUTHORITY_MARK));
                    assert_eq!(image.pixel(x, ASK_SHADOW + look::MARK_BAND - 1), Some(rim));
                }
                assert!(
                    image.pixels.iter().filter(|&&pixel| pixel == card).count() > 1000,
                    "{canvas:#x} at {scale}"
                );
                let before = image.clone();
                state.set_frames(crate::model::scene::FrameTheme::new(
                    [0xffaa_bbee, 0xffbb_3377, !canvas | 0xff00_0000],
                    None,
                    crate::model::scene::FrameStyle {
                        border: 0,
                        radius: 14,
                        shadow: 12,
                    },
                    crate::model::icons::IconTreatment::Solid,
                ));
                state.rebuild_active_ask_layout_and_render();
                assert_eq!(&before, state.ask_rendered_image().unwrap().1);
                let after = state.asks.active().unwrap();
                assert_eq!(
                    (
                        after.card_rect_local,
                        after.yes_rect_desktop,
                        after.no_rect_desktop,
                        after.max_scroll
                    ),
                    geometry
                );
                assert!(!state.shares.yolo_mode());
                state.dismiss_active_ask();
            }
        }
    }

    #[test]
    fn ask_palette_ignores_theme_changes() {
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (1280, 800), 60_000);
        state.activate_ask(PendingAsk {
            tone: None,
            conn_id: OWN_ASK_CONN,
            id: "theme-test".into(),
            act: AskAct::Own(yolo_words(YoloDuration::OneHour)),
            caller: AskCaller::Person,
            own: Some(OwnAsk::YoloMode(YoloDuration::OneHour)),
        });
        let before_pixels = state.ask_rendered_image().unwrap().1.pixels.clone();
        state.set_theme_colors([0xff12_3456, 0xff65_4321, 0xffab_cdef]);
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
            tone: None,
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
