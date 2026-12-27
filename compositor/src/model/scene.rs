pub(crate) mod agent_pointer;
mod material;

use crate::{
    geometry::Rect,
    image::contrast,
    model::{icons::IconTreatment, ids::SurfaceId},
};
pub(crate) use material::{FrameStyle, Tile};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct FrameTheme {
    colors: [u32; 3],
    agent: Option<u32>,
    style: FrameStyle,
    icons: IconTreatment,
}

impl FrameTheme {
    pub(crate) fn new(colors: [u32; 3], agent: Option<u32>, style: FrameStyle, icons: IconTreatment) -> Self {
        Self {
            colors,
            agent,
            style,
            icons,
        }
    }

    pub(crate) fn plain(colors: [u32; 3]) -> Self {
        Self::new(colors, None, FrameStyle::default(), IconTreatment::default())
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

    pub(crate) fn agent(self) -> u32 {
        let against = |colour: &u32| contrast(*colour, self.background());
        self.agent.unwrap_or_else(|| {
            if against(&FRAME_AGENT) >= against(&FRAME_AGENT_ON_LIGHT) {
                FRAME_AGENT
            } else {
                FRAME_AGENT_ON_LIGHT
            }
        })
    }

    pub(crate) fn style(self) -> FrameStyle {
        self.style
    }
}

/// The reserved window border and maximum outline width in logical pixels.
pub const FRAME_WIDTH: i32 = 2;

/// The width of the Agent's ring outside a frame's own, in logical pixels.
pub(crate) const AGENT_RING: i32 = 1;

/// The frame of the window that holds the keyboard: CrowbarOS Nullkeel Ice (`#49D7E8`).
pub const FRAME_FOCUSED: u32 = 0xff49_d7e8;
/// The frame of every other window: CrowbarOS Nullkeel Dark Line (`#364957`).
pub const FRAME_UNFOCUSED: u32 = 0xff36_4957;
/// The Agent's colour on a dark desktop until the shell sends the theme's.
pub const FRAME_AGENT: u32 = 0xffe7_81d2;
/// The Agent's colour on a light desktop until the shell sends the theme's.
pub const FRAME_AGENT_ON_LIGHT: u32 = 0xff98_1e87;

/// A shape Fulcrum draws at the exact size it is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Glyph {
    Close,
    Agent,
    /// The Agent's pointer, its glow in the glyph's colour.
    AgentPointer,
}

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
    Icon {
        rect: Rect,
        surface: SurfaceId,
        serial: u64,
    },
    /// An anti-aliased glyph tinted with `colour`.
    Glyph {
        rect: Rect,
        colour: u32,
        glyph: Glyph,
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
            | Element::Glyph { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Ask { rect, .. } => rect,
        }
    }

    pub(crate) fn rescale(&mut self, scale: impl Fn(Rect) -> Rect) {
        match self {
            Element::Surface { clip: Some(clip), .. } => *clip = scale(*clip),
            Element::Frame { rect, tile } => tile.rescale(*rect, &scale),
            _ => {}
        }
        let rect = self.rect_mut();
        *rect = scale(*rect);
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
            | Element::Glyph { rect, .. }
            | Element::Scrim { rect, .. }
            | Element::Ask { rect, .. } => *rect,
        }
    }
}

/// Who a scene is drawn for, which decides what it says of the Agent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Audience {
    /// The person's display, and their picture or recording of it: whose each window
    /// is, and which ones a thread is using.
    Person,
    /// An app's picture of a display: which windows a thread is using.
    App,
    /// A capture a thread asked for: neither.
    Thread,
}

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq)]
pub(crate) enum OutputView {
    Live(u64),
    Capture(u64),
    Mirror(u64),
}

impl OutputView {
    pub(crate) fn number(self) -> u64 {
        match self {
            Self::Live(number) | Self::Capture(number) | Self::Mirror(number) => number,
        }
    }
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

pub(crate) fn fit((width, height): (i32, i32), (tw, th): (i32, i32)) -> Rect {
    if width <= 0 || height <= 0 || tw <= 0 || th <= 0 {
        return Rect::default();
    }
    let (w, h) = (i64::from(width), i64::from(height));
    let (width, height) = if w * i64::from(th) >= h * i64::from(tw) {
        (tw, ((h * i64::from(tw) + w / 2) / w).max(1) as i32)
    } else {
        (((w * i64::from(th) + h / 2) / h).max(1) as i32, th)
    };
    Rect::new((tw - width) / 2, (th - height) / 2, width, height)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_mirror_centres_the_largest_fit_and_rounds_the_other_edge_to_a_pixel() {
        assert_eq!(fit((6144, 2560), (3840, 2160)), Rect::new(0, 280, 3840, 1600));
        assert_eq!(fit((3, 2), (4, 4)), Rect::new(0, 0, 4, 3));
        assert_eq!(fit((0, 1), (4, 4)), Rect::default());
        let lengths = [1, 2, 3, 7, 16, 511, 1080, 3840, 6144, 65535, i32::MAX];
        for w in lengths {
            for h in lengths {
                for tw in lengths {
                    for th in lengths {
                        let r = fit((w, h), (tw, th));
                        assert!((1..=tw).contains(&r.width) && (1..=th).contains(&r.height));
                        assert_eq!((r.x, r.y), ((tw - r.width) / 2, (th - r.height) / 2));
                        let (w, h) = (i64::from(w), i64::from(h));
                        let (actual, ideal, unit) = if w * i64::from(th) >= h * i64::from(tw) {
                            assert_eq!(r.width, tw);
                            (r.height, h * i64::from(tw), w)
                        } else {
                            assert_eq!(r.height, th);
                            (r.width, w * i64::from(th), h)
                        };
                        if ideal < unit {
                            assert_eq!(actual, 1);
                        } else {
                            let error = 2 * (i64::from(actual) * unit - ideal);
                            assert!(-unit < error && error <= unit);
                        }
                    }
                }
            }
        }
    }
}
