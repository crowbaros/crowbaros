use std::{
    collections::{HashMap, VecDeque},
    os::unix::net::{UnixListener, UnixStream},
    time::Instant,
};

use crate::{event_loop::TimerId, frames::Unread, geometry::Rect, image::Image, text::TrustedFonts};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AskCaller {
    Person,
    Thread(String),
}

impl AskCaller {
    pub(crate) fn is_thread(&self) -> bool {
        matches!(self, Self::Thread(_))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AskButton {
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
pub(crate) enum OwnAsk {
    YoloMode,
    /// A root allowance for the thread, asked while Lever's connection
    /// `session` was the one Fulcrum had. A yes after Lever restarted gives
    /// nothing.
    RootAllowance {
        thread: String,
        session: u64,
    },
}

/// The thread's root allowances and YOLO mode, as the shell is told of them.
#[doc(hidden)]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RootState {
    pub yolo: bool,
    pub allowances: Vec<String>,
}

pub(crate) struct RootHelperListener {
    pub(crate) listener: UnixListener,
    pub(crate) uid: u32,
}

pub(crate) struct RootHelperConnection {
    pub(crate) versioned: bool,
    pub(crate) stream: UnixStream,
    pub(crate) input: Unread,
    pub(crate) output: Vec<u8>,
    pub(crate) writing: bool,
}

pub(crate) struct PendingAsk {
    pub(crate) conn_id: u64,
    pub(crate) id: String,
    pub(crate) act: String,
    pub(crate) caller: AskCaller,
    pub(crate) own: Option<OwnAsk>,
}

pub(crate) struct AskChrome {
    pub(crate) title: crate::text::ShapedText,
    pub(crate) allow_label: Option<crate::text::ShapedText>,
    pub(crate) subtitle: crate::text::ShapedText,
    pub(crate) hint_scroll: crate::text::ShapedText,
    pub(crate) hint_wait: crate::text::ShapedText,
    pub(crate) hint_ready: crate::text::ShapedText,
    pub(crate) no_label: crate::text::ShapedText,
    pub(crate) yes_scroll: crate::text::ShapedText,
    pub(crate) yes_wait: crate::text::ShapedText,
    pub(crate) yes_ready: crate::text::ShapedText,
}

pub(crate) struct ActiveAsk {
    pub(crate) conn_id: u64,
    pub(crate) id: String,
    pub(crate) act: String,
    pub(crate) caller: AskCaller,
    pub(crate) own: Option<OwnAsk>,
    /// Scroll offset into the canonical act viewport, in logical pixels.
    pub(crate) scroll_y: i32,
    /// Maximum scroll offset in logical pixels (`0` when the whole act fits).
    pub(crate) max_scroll: i32,
    /// The draw of the ask's display that first holds the card as it is now.
    /// The wait starts when the display has shown that frame, not when the
    /// card was drawn into its image.
    pub(crate) shown_from: Option<u64>,
    /// When a display first showed the ask unchanged, uncovered, and at its
    /// end.
    pub(crate) dwell_started: Option<Instant>,
    pub(crate) dwell_generation: u64,
    pub(crate) dwell_timer: Option<TimerId>,
    pub(crate) progress_timer: Option<TimerId>,
    pub(crate) ready: bool,
    pub(crate) hovered: Option<AskButton>,
    pub(crate) pressed: Option<AskButton>,
    pub(crate) dragging_scrollbar: bool,
    pub(crate) output_number: Option<u64>,
    pub(crate) output_origin: (i32, i32),
    pub(crate) output_logical_size: (i32, i32),
    pub(crate) scale_120: u32,
    /// Where the ask darkens and draws, in output-local logical coordinates.
    pub(crate) region_local: Rect,
    /// Card rectangle in output-local logical coordinates.
    pub(crate) card_rect_local: Rect,
    /// Card rectangle in desktop logical coordinates.
    pub(crate) card_rect_desktop: Rect,
    pub(crate) yes_rect_desktop: Rect,
    pub(crate) no_rect_desktop: Rect,
    /// "Allow this thread…", on a thread's ask alone.
    pub(crate) allow_rect_desktop: Option<Rect>,
    pub(crate) act_box_desktop: Rect,
    /// The hint's height in logical pixels, every line of it.
    pub(crate) hint_height: i32,
    pub(crate) scrollbar_rect_desktop: Option<Rect>,
    /// Cached shaped canonical act (rebuilt only on act text or display layout change).
    pub(crate) shaped_act: Option<crate::text::ShapedText>,
    /// Cached shaped static chrome labels (rebuilt only on layout/scale change).
    pub(crate) chrome: Option<AskChrome>,
    pub(crate) cached_image: Option<Image>,
    pub(crate) serial: u64,
}

#[derive(Default)]
pub(crate) struct Asks {
    pub(crate) listener: Option<RootHelperListener>,
    pub(crate) connections: HashMap<u64, RootHelperConnection>,
    pub(crate) next_conn: u64,
    next_serial: u64,
    pub(crate) active: Option<ActiveAsk>,
    /// The person's asks waiting behind the one shown.
    pub(crate) queue: VecDeque<PendingAsk>,
    /// Threads' asks waiting for the Agent's surface to show, or behind the
    /// one shown.
    pub(crate) thread_queue: VecDeque<PendingAsk>,
    /// True while no display shows the ask though the desktop is unlocked:
    /// another virtual terminal is showing. The wait stops and starts afresh.
    pub(crate) covered: bool,
    /// Lazily loaded root-owned system fonts (`TrustedFonts`).
    pub(crate) fonts: Option<TrustedFonts>,
    /// The threads that hold a root allowance, in Fulcrum's memory alone.
    pub(crate) root_allowances: std::collections::BTreeSet<String>,
}

impl Asks {
    pub(crate) fn fonts(&mut self) -> &mut TrustedFonts {
        self.fonts.get_or_insert_with(TrustedFonts::load_system)
    }

    pub(crate) fn next_serial(&mut self) -> u64 {
        self.next_serial = self.next_serial.wrapping_add(1).max(1);
        self.next_serial
    }
}
