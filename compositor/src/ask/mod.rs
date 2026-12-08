//! Fulcrum's self-rendered, unthemed asks and the root helper's socket
//! (ADR 0054, ADR 0055).
//!
//! The root helper connects to `--root-helper-socket`, checked with
//! `SO_PEERCRED` against `--root-helper-uid` (0 in Base). It sends the exact
//! canonical act bytes it will run. Fulcrum draws the ask itself above every
//! surface on the active display using root-owned system fonts (`text.rs`),
//! never trusting any client buffer or user font.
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

use std::{
    collections::{HashMap, VecDeque},
    os::unix::net::{UnixListener, UnixStream},
    time::{Duration, Instant},
};

use crate::{event_loop::TimerId, frames::Unread, geometry::Rect, image::Image, json::quote, text::TrustedFonts};

mod authority;
mod input;
mod lifecycle;
mod render;
mod socket;

/// Protocol version spoken on the root helper's ask socket.
pub const VERSION: u32 = 1;
/// Minimum unchanged, uncovered display time before a real yes counts (ADR 0054).
pub const ASK_DWELL: Duration = Duration::from_millis(500);
/// Visual progress repaint interval while the half-second wait is running.
const ASK_PROGRESS_TICK: Duration = Duration::from_millis(50);
/// Longest request frame accepted from the root helper (256 KiB).
pub const MAX_ASK_FRAME: usize = 256 * 1024;
/// Maximum queued outbound bytes per root helper connection.
pub const MAX_ASK_PENDING: usize = 2 * 1024 * 1024;
/// Maximum concurrent root helper connections.
pub const MAX_ROOT_CONNECTIONS: usize = 16;
/// Maximum of the person's own asks waiting behind the one shown, across
/// every connection.
pub const MAX_QUEUED_ASKS: usize = 64;
/// Maximum threads' asks waiting for the Agent's surface or behind the one
/// shown, apart from the person's.
pub const MAX_QUEUED_THREAD_ASKS: usize = 32;
/// Maximum length of an ask identifier.
const MAX_ID_BYTES: usize = 128;
/// Maximum length of the canonical act text in one ask.
const MAX_ACT_BYTES: usize = 128 * 1024;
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
#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AskTestState {
    pub id: String,
    /// The thread that asked, or `None` for the person's own ask.
    pub thread: Option<String>,
    pub act: String,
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

#[derive(Clone, Debug, PartialEq, Eq)]
enum AskCaller {
    Person,
    Thread(String),
}

impl AskCaller {
    fn is_thread(&self) -> bool {
        matches!(self, Self::Thread(_))
    }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AskButton {
    Yes,
    No,
    /// On a thread's ask: raise Fulcrum's own ask for that thread's root
    /// allowance.
    Allow,
}

/// An ask of Fulcrum's own, raised from the Agent's surface: what a yes to
/// it turns on. It draws as the person's own ask does, and its answer goes
/// to no connection.
#[derive(Clone, Debug, PartialEq, Eq)]
enum OwnAsk {
    YoloMode,
    /// A root allowance for the thread, asked while Lever's connection
    /// `session` was the one Fulcrum had. A yes after Lever restarted gives
    /// nothing.
    RootAllowance {
        thread: String,
        session: u64,
    },
}

/// The connection an ask of Fulcrum's own is filed under: never one the
/// root helper holds, so nothing is sent for it.
const OWN_ASK_CONN: u64 = u64::MAX;

/// The ID an ask of Fulcrum's own carries in the tests' snapshot.
const OWN_YOLO_ID: &str = "yolo-mode";
const OWN_ALLOWANCE_ID: &str = "root-allowance";

/// What a yes to YOLO mode opens, as Fulcrum's own ask shows it.
const YOLO_ACT: &str = "YOLO mode, for the whole machine.\n\
While it is on, nothing asks:\n\
- every thread, and every program of yours, may act as root;\n\
- the Agent may take the clipboard and captures, and use any app's window, without a share.\n\
Each take and each use still draws its outline and shows in the mark.\n\
It ends when you switch it off, or when Fulcrum or the machine restarts.\n\
While the desktop is locked, nothing of yours is taken or used, and acts as root go on.";

fn root_allowance_act(thread: &str) -> String {
    format!(
        "A root allowance, for thread {thread}.\n\
While it is on, thread {thread} acts as root with no ask.\n\
Other threads still ask. Captures, the clipboard, and use of your windows keep their own shares.\n\
It ends when you switch it off, when the thread ends, is archived, or is deleted, \
or when Fulcrum, Lever, or the machine restarts.\n\
It stays on while the desktop is locked."
    )
}

/// The thread's root allowances and YOLO mode, as the shell is told of them.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RootState {
    pub yolo: bool,
    pub allowances: Vec<String>,
}

struct RootHelperListener {
    listener: UnixListener,
    uid: u32,
}

struct RootHelperConnection {
    versioned: bool,
    stream: UnixStream,
    input: Unread,
    output: Vec<u8>,
    writing: bool,
}

struct PendingAsk {
    conn_id: u64,
    id: String,
    act: String,
    caller: AskCaller,
    own: Option<OwnAsk>,
}

struct AskChrome {
    title: crate::text::ShapedText,
    allow_label: Option<crate::text::ShapedText>,
    subtitle: crate::text::ShapedText,
    hint_scroll: crate::text::ShapedText,
    hint_wait: crate::text::ShapedText,
    hint_ready: crate::text::ShapedText,
    no_label: crate::text::ShapedText,
    yes_scroll: crate::text::ShapedText,
    yes_wait: crate::text::ShapedText,
    yes_ready: crate::text::ShapedText,
}

struct ActiveAsk {
    conn_id: u64,
    id: String,
    act: String,
    caller: AskCaller,
    own: Option<OwnAsk>,
    /// Scroll offset into the canonical act viewport, in logical pixels.
    scroll_y: i32,
    /// Maximum scroll offset in logical pixels (`0` when the whole act fits).
    max_scroll: i32,
    /// The draw of the ask's display that first holds the card as it is now.
    /// The wait starts when the display has shown that frame, not when the
    /// card was drawn into its image.
    shown_from: Option<u64>,
    /// When a display first showed the ask unchanged, uncovered, and at its
    /// end.
    dwell_started: Option<Instant>,
    dwell_generation: u64,
    dwell_timer: Option<TimerId>,
    progress_timer: Option<TimerId>,
    ready: bool,
    hovered: Option<AskButton>,
    pressed: Option<AskButton>,
    dragging_scrollbar: bool,
    output_number: Option<u64>,
    output_origin: (i32, i32),
    output_logical_size: (i32, i32),
    scale_120: u32,
    /// Where the ask darkens and draws, in output-local logical coordinates.
    region_local: Rect,
    /// Card rectangle in output-local logical coordinates.
    card_rect_local: Rect,
    /// Card rectangle in desktop logical coordinates.
    card_rect_desktop: Rect,
    yes_rect_desktop: Rect,
    no_rect_desktop: Rect,
    /// "Allow this thread…", on a thread's ask alone.
    allow_rect_desktop: Option<Rect>,
    act_box_desktop: Rect,
    /// The hint's height in logical pixels, every line of it.
    hint_height: i32,
    scrollbar_rect_desktop: Option<Rect>,
    /// Cached shaped canonical act (rebuilt only on act text or display layout change).
    shaped_act: Option<crate::text::ShapedText>,
    /// Cached shaped static chrome labels (rebuilt only on layout/scale change).
    chrome: Option<AskChrome>,
    cached_image: Option<Image>,
    serial: u64,
}

#[derive(Default)]
pub(crate) struct Asks {
    listener: Option<RootHelperListener>,
    connections: HashMap<u64, RootHelperConnection>,
    next_conn: u64,
    next_serial: u64,
    active: Option<ActiveAsk>,
    /// The person's asks waiting behind the one shown.
    queue: VecDeque<PendingAsk>,
    /// Threads' asks waiting for the Agent's surface to show, or behind the
    /// one shown.
    thread_queue: VecDeque<PendingAsk>,
    /// True while no display shows the ask though the desktop is unlocked:
    /// another virtual terminal is showing. The wait stops and starts afresh.
    covered: bool,
    /// Lazily loaded root-owned system fonts (`TrustedFonts`).
    fonts: Option<TrustedFonts>,
    /// The threads that hold a root allowance, in Fulcrum's memory alone.
    root_allowances: std::collections::BTreeSet<String>,
}

impl Asks {
    fn fonts(&mut self) -> &mut TrustedFonts {
        self.fonts.get_or_insert_with(TrustedFonts::load_system)
    }

    fn next_serial(&mut self) -> u64 {
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.next_serial
    }
}

fn rect_contains(rect: Rect, x: i32, y: i32) -> bool {
    x >= rect.x && y >= rect.y && x < rect.x.saturating_add(rect.width) && y < rect.y.saturating_add(rect.height)
}

/// Fulcrum's answer to an ask: the `id` and the exact `act` it was for.
fn decision_reply(id: &str, decision: &str, reason: Option<&str>, act: &str) -> String {
    let reason = reason.map_or(String::new(), |reason| format!(",\"reason\":{}", quote(reason)));
    format!(
        "{{\"reply\":\"ask\",\"id\":{},\"decision\":{}{reason},\"act\":{}}}",
        quote(id),
        quote(decision),
        quote(act)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::State;

    #[test]
    fn dwell_threshold_is_strictly_half_a_second() {
        assert_eq!(ASK_DWELL, Duration::from_millis(500));
        let start = Instant::now();
        assert!((start + Duration::from_millis(499)).saturating_duration_since(start) < ASK_DWELL);
        assert!((start + Duration::from_millis(500)).saturating_duration_since(start) >= ASK_DWELL);
    }

    #[test]
    fn rect_contains_checks_half_open_bounds() {
        let r = Rect::new(10, 20, 100, 40);
        assert!(rect_contains(r, 10, 20));
        assert!(rect_contains(r, 109, 59));
        assert!(!rect_contains(r, 110, 59));
        assert!(!rect_contains(r, 109, 60));
        assert!(!rect_contains(r, 9, 20));
    }

    #[test]
    fn ask_palette_ignores_theme_changes() {
        let mut state = State::new().unwrap();
        let output = state.add_output("HEADLESS-1", (1280, 800), 60_000);
        state.activate_ask(PendingAsk {
            conn_id: OWN_ASK_CONN,
            id: "theme-test".into(),
            act: "rm -rf /tmp/example".into(),
            caller: AskCaller::Person,
            own: None,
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
            act: "systemctl restart foo".into(),
            caller: AskCaller::Person,
            own: Some(OwnAsk::YoloMode),
        });
        let yes = state.asks.active.as_ref().unwrap().yes_rect_desktop;
        state.pointer = (f64::from(yes.x + yes.width / 2), f64::from(yes.y + yes.height / 2));
        assert!(!state.ask_is_ready(Instant::now()));

        state.ask_pointer_button(BTN_LEFT, true);
        assert_eq!(state.asks.active.as_ref().unwrap().pressed, None);

        let active = state.asks.active.as_mut().unwrap();
        active.shown_from = None;
        active.dwell_started = Some(Instant::now() - ASK_DWELL - Duration::from_millis(10));
        assert!(state.ask_is_ready(Instant::now()));

        state.ask_pointer_button(BTN_LEFT, false);
        assert!(state.asks.active.is_some());
        assert!(!state.shares.yolo_mode);
    }
}
