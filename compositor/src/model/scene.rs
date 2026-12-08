use crate::{geometry::Rect, model::ids::SurfaceId};

/// The width of the frame the compositor draws around every window, in
/// pixels (ADR 0020).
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
    Surface { surface: SurfaceId, rect: Rect },
    /// A rectangle of one opaque colour: part of a frame.
    Solid { rect: Rect, colour: u32 },
    /// The cursor theme's image of a shape, drawn into `rect` (see
    /// `xcursor.rs`).
    Cursor { shape: u32, rect: Rect },
    /// The compositor-drawn Agent's pointer sprite, tinted with `accent`
    /// (ADR 0046).
    AgentPointer { rect: Rect, accent: u32 },
    /// A semi-transparent premultiplied backdrop scrim (for trusted asks).
    Scrim { rect: Rect, colour: u32 },
    /// Fulcrum's self-rendered, unthemed ask card (ADR 0054).
    Ask { rect: Rect, serial: u64 },
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub size: (i32, i32),
    pub background: u32,
    pub elements: Vec<Element>,
}
