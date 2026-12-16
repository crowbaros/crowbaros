use crate::{
    geometry::Rect,
    model::{modes::Mode, scene::FRAME_WIDTH},
};
use fulcrum_wire::protocol::{
    cursor_shape_v1::wp_cursor_shape_device_v1::shape, xdg_shell::xdg_toplevel::resize_edge as edge,
};

pub(crate) const HEIGHT: i32 = 30;
const BUTTON: i32 = 20;
const PADDING: i32 = 10;
const GAP: i32 = 8;
pub(crate) const MIN_TILE_WIDTH: i32 = 32 + 4 * BUTTON + 3 * GAP + PADDING;
const GRAB: i32 = FRAME_WIDTH + 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    Move,
    Resize(u32),
    Minimize,
    Maximize,
    Restore,
    Tile,
    Close,
}

pub(crate) fn outer(content: Rect, height: i32) -> Rect {
    Rect::new(
        content.x,
        content.y.saturating_sub(height),
        content.width,
        content.height.saturating_add(height),
    )
}

pub(crate) fn reserve(mut bounds: Rect, height: i32) -> Rect {
    bounds.y += height;
    bounds.height = (bounds.height - height).max(1);
    bounds
}

pub(crate) fn buttons(bar: Rect, mode: Mode) -> impl Iterator<Item = (Part, Rect)> {
    let third = if mode == Mode::Floating {
        Part::Tile
    } else {
        Part::Restore
    };
    [Part::Close, third, Part::Maximize, Part::Minimize]
        .into_iter()
        .enumerate()
        .filter_map(move |(index, part)| {
            let offset = bar.width - PADDING - BUTTON - index as i32 * (BUTTON + GAP);
            (offset >= 0).then(|| {
                (
                    part,
                    Rect::new(bar.x + offset, bar.y + (HEIGHT - BUTTON) / 2, BUTTON, BUTTON),
                )
            })
        })
}

pub(crate) fn hit(content: Rect, height: i32, mode: Mode, (x, y): (i32, i32)) -> Option<Part> {
    if mode == Mode::Fullscreen {
        return None;
    }
    let rect = outer(content, height);
    if rect.contains(x, y) {
        if y >= content.y {
            return None;
        }
        return Some(
            buttons(rect, mode)
                .find(|(_, r)| r.contains(x, y))
                .map_or(Part::Move, |(part, _)| part),
        );
    }
    let right = rect.x.saturating_add(rect.width);
    let bottom = rect.y.saturating_add(rect.height);
    if x < rect.x.saturating_sub(GRAB)
        || x >= right.saturating_add(GRAB)
        || y < rect.y.saturating_sub(GRAB)
        || y >= bottom.saturating_add(GRAB)
    {
        return None;
    }
    let horizontal = if x < rect.x {
        edge::LEFT
    } else if x >= right {
        edge::RIGHT
    } else {
        0
    };
    let vertical = if y < rect.y {
        edge::TOP
    } else if y >= bottom {
        edge::BOTTOM
    } else {
        0
    };
    match mode {
        Mode::Floating => Some(Part::Resize(horizontal | vertical)),
        Mode::Left if horizontal == edge::RIGHT && vertical == 0 => Some(Part::Resize(horizontal)),
        Mode::Right if horizontal == edge::LEFT && vertical == 0 => Some(Part::Resize(horizontal)),
        _ => None,
    }
}

pub(crate) fn cursor(edges: u32) -> u32 {
    match edges {
        edge::TOP | edge::BOTTOM => shape::NS_RESIZE,
        edge::LEFT | edge::RIGHT => shape::EW_RESIZE,
        edge::TOP_LEFT | edge::BOTTOM_RIGHT => shape::NWSE_RESIZE,
        edge::BOTTOM_LEFT | edge::TOP_RIGHT => shape::NESW_RESIZE,
        _ => shape::DEFAULT,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct Palette {
    pub(crate) surface: u32,
    pub(crate) ink: u32,
    pub(crate) hover: u32,
}

impl Palette {
    pub(crate) fn from_canvas(canvas: u32) -> Self {
        let [_, r, g, b] = canvas.to_be_bytes();
        let light = crate::image::light_canvas(canvas);
        let surface = [r, g, b].map(|c| {
            if light {
                c.saturating_sub(10).max(196)
            } else {
                c.saturating_add(16).min(64)
            }
        });
        let opaque = |[r, g, b]: [u8; 3]| u32::from_be_bytes([255, r, g, b]);
        Self {
            surface: opaque(surface),
            ink: if light { 0xff22_2222 } else { 0xffe5_e5e5 },
            hover: opaque(surface.map(|c| if light { c - 28 } else { c + 28 })),
        }
    }

    pub(crate) fn control(self, part: Part, hovered: bool) -> (u32, u32) {
        match (part, hovered) {
            (_, false) => (self.surface, self.ink),
            (Part::Close, true) => (0xffbf_3844, 0xffff_ffff),
            (_, true) => (self.hover, self.ink),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::image::contrast;

    #[test]
    fn controls_stay_legible_on_neutral_and_coloured_canvases() {
        for r in (0..=255).step_by(17) {
            for g in (0..=255).step_by(17) {
                for b in (0..=255).step_by(17) {
                    let canvas = u32::from_be_bytes([255, r, g, b]);
                    let palette = Palette::from_canvas(canvas);
                    assert!(contrast(palette.surface, palette.ink) >= 7.0, "{canvas:#x}");
                    for part in [Part::Minimize, Part::Maximize, Part::Tile, Part::Restore, Part::Close] {
                        let (fill, ink) = palette.control(part, true);
                        assert_ne!(fill, palette.surface);
                        assert!(contrast(fill, ink) >= 4.5, "{part:?} on {canvas:#x}");
                    }
                }
            }
        }
        let studio = Palette::from_canvas(0xff11_1111);
        assert_eq!(studio.surface, 0xff21_2121);
        assert_eq!(studio.ink, 0xffe5_e5e5);
        assert_eq!(studio.hover, 0xff3d_3d3d);
    }
}
