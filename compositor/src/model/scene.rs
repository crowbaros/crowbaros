mod material;

use crate::{
    geometry::Rect,
    model::{icons::IconTreatment, ids::SurfaceId},
};
pub(crate) use material::{FrameStyle, Tile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameTheme {
    colors: [u32; 3],
    style: FrameStyle,
    icons: IconTreatment,
}

impl FrameTheme {
    pub(crate) fn new(colors: [u32; 3], style: FrameStyle, icons: IconTreatment) -> Self {
        Self { colors, style, icons }
    }

    pub(crate) fn plain(colors: [u32; 3]) -> Self {
        Self::new(colors, FrameStyle::default(), IconTreatment::default())
    }

    pub(crate) fn icons(self) -> IconTreatment {
        self.icons
    }

    pub(crate) fn focused(self) -> u32 {
        self.colors[0]
    }

    pub(crate) fn unfocused(self) -> u32 {
        self.colors[1]
    }

    pub(crate) fn background(self) -> u32 {
        self.colors[2]
    }

    pub(crate) fn style(self) -> FrameStyle {
        self.style
    }
}

/// The reserved window border and maximum outline width in logical pixels.
pub const FRAME_WIDTH: i32 = 2;

/// The frame of the window that holds the keyboard: CrowbarOS Nullkeel Ice (`#49D7E8`).
pub const FRAME_FOCUSED: u32 = 0xff49_d7e8;
/// The frame of every other window: CrowbarOS Nullkeel Dark Line (`#364957`).
pub const FRAME_UNFOCUSED: u32 = 0xff36_4957;

/// One thing an output shows.
#[doc(hidden)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Element {
    /// A surface, drawn into `rect` at the size it is shown, in the output's
    /// pixels.
    Surface {
        surface: SurfaceId,
        rect: Rect,
        clip: Option<Rect>,
    },
    /// A rectangle of one opaque colour: part of a frame.
    Solid {
        rect: Rect,
        colour: u32,
    },
    Frame {
        rect: Rect,
        tile: Tile,
    },
    /// The cursor theme's image of a shape at `scale_120`, drawn into `rect`
    /// (see `xcursor.rs`).
    Cursor {
        shape: u32,
        scale_120: u32,
        rect: Rect,
    },
    /// The compositor-drawn Agent's pointer sprite, tinted with `accent`.
    AgentPointer {
        rect: Rect,
        accent: u32,
    },
    Icon {
        rect: Rect,
        surface: SurfaceId,
        serial: u64,
    },
    /// Anti-aliased Close (`×`) control glyph tinted with `colour`.
    CloseGlyph {
        rect: Rect,
        colour: u32,
    },
    /// A semi-transparent premultiplied backdrop scrim (for trusted asks).
    Scrim {
        rect: Rect,
        colour: u32,
    },
    /// Fulcrum's self-rendered ask card.
    Ask {
        rect: Rect,
        serial: u64,
    },
}

impl Element {
    fn rect_mut(&mut self) -> &mut Rect {
        match self {
            Element::Surface { rect, .. }
            | Element::Solid { rect, .. }
            | Element::Frame { rect, .. }
            | Element::Cursor { rect, .. }
            | Element::Icon { rect, .. }
            | Element::CloseGlyph { rect, .. }
            | Element::AgentPointer { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Ask { rect, .. } => rect,
        }
    }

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
            | Element::CloseGlyph { rect, .. }
            | Element::AgentPointer { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Ask { rect, .. } => *rect,
        }
    }
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum OutputView {
    Live(u64),
    Capture(u64),
}

#[doc(hidden)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scene {
    pub(crate) output: Option<OutputView>,
    pub size: (i32, i32),
    pub background: u32,
    pub elements: Vec<Element>,
}

impl Scene {
    /// The part of the scene inside `area`, with `area`'s corner at the scene's.
    pub(crate) fn cropped(mut self, area: Rect) -> Scene {
        self.elements.retain(|element| element.visible_rect().overlaps(&area));
        for element in &mut self.elements {
            if let Element::Surface { clip: Some(clip), .. } = element {
                *clip = clip.translated(-area.x, -area.y);
            }
            let rect = element.rect_mut();
            *rect = rect.translated(-area.x, -area.y);
        }
        self.size = (area.width, area.height);
        self
    }
}
