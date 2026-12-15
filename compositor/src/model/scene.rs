use crate::{geometry::Rect, model::ids::SurfaceId};

/// The width of the frame the compositor draws around every window, in
/// pixels.
pub const FRAME_WIDTH: i32 = 2;

/// The frame of the window that holds the keyboard: CrowbarOS Nullkeel Ice (`#49D7E8`).
pub const FRAME_FOCUSED: u32 = 0xff49_d7e8;
/// The frame of every other window: CrowbarOS Nullkeel Dark Line (`#364957`).
pub const FRAME_UNFOCUSED: u32 = 0xff36_4957;

/// One thing an output shows.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Element {
    /// A surface, drawn into `rect` at the size it is shown, in the output's
    /// pixels.
    Surface {
        surface: SurfaceId,
        rect: Rect,
        clip: Option<Rect>,
    },
    /// A rectangle of one opaque colour: part of a frame.
    Solid { rect: Rect, colour: u32 },
    Frame {
        rect: Rect,
        tile: crate::model::frame::Tile,
    },
    /// The cursor theme's image of a shape at `scale_120`, drawn into `rect`
    /// (see `xcursor.rs`).
    Cursor { shape: u32, scale_120: u32, rect: Rect },
    /// The compositor-drawn Agent's pointer sprite, tinted with `accent`.
    AgentPointer { rect: Rect, accent: u32 },
    Icon {
        rect: Rect,
        surface: SurfaceId,
        serial: u64,
    },
    /// A semi-transparent premultiplied backdrop scrim (for trusted asks).
    Scrim { rect: Rect, colour: u32 },
    /// Fulcrum's self-rendered ask card.
    Ask { rect: Rect, serial: u64 },
}

impl Element {
    pub(crate) fn visible_rect(&self) -> Rect {
        match self {
            Element::Surface {
                rect, clip: Some(clip), ..
            } => rect.intersection(clip),
            Element::Surface { rect, .. }
            | Element::Solid { rect, .. }
            | Element::Frame { rect, .. }
            | Element::Cursor { rect, .. }
            | Element::Icon { rect, .. }
            | Element::AgentPointer { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Ask { rect, .. } => *rect,
        }
    }
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub size: (i32, i32),
    pub background: u32,
    pub elements: Vec<Element>,
}
