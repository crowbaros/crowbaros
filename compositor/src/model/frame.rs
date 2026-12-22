use crate::{
    geometry::Rect,
    image::{Image, contrast, scaled},
    model::{
        modes::Mode,
        scene::{FRAME_WIDTH, Glyph},
    },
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
const INK_ON_LIGHT: u32 = 0xff22_2222;

/// The Agent's colour on a dark titlebar until the shell sends the theme's.
pub const FRAME_AGENT: u32 = 0xffe7_81d2;
/// The Agent's colour on a light titlebar until the shell sends the theme's.
pub const FRAME_AGENT_ON_LIGHT: u32 = 0xff98_1e87;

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
            ink: if light { INK_ON_LIGHT } else { 0xffe5_e5e5 },
            hover: opaque(surface.map(|c| if light { c - 28 } else { c + 28 })),
        }
    }

    pub(crate) fn agent(self, asked: Option<u32>) -> u32 {
        asked
            .filter(|colour| contrast(*colour, self.surface) >= 3.)
            .unwrap_or(if self.ink == INK_ON_LIGHT {
                FRAME_AGENT_ON_LIGHT
            } else {
                FRAME_AGENT
            })
    }

    pub(crate) fn control(self, part: Part, hovered: bool) -> (u32, u32) {
        match (part, hovered) {
            (_, false) => (self.surface, self.ink),
            (Part::Close, true) => (0xffbf_3844, 0xffff_ffff),
            (_, true) => (self.hover, self.ink),
        }
    }
}

pub(crate) fn glyph_image(glyph: Glyph, width: i32, height: i32, colour: u32) -> Image {
    match glyph {
        Glyph::Close => close_glyph_image(width, height, colour),
        Glyph::Agent => agent_sign_image(width, height, colour),
    }
}

fn agent_sign_image(width: i32, height: i32, colour: u32) -> Image {
    const SIDE: usize = 96;
    const MASK: &[u8; SIDE * SIDE] = include_bytes!("../../assets/robot-96.alpha");
    let mut image = Image::new(width, height);
    if width <= 0 || height <= 0 {
        return image;
    }
    let spans = |extent: i32| {
        let step = SIDE as f32 / extent as f32;
        (0..extent)
            .map(|at| {
                let (start, end) = (at as f32 * step, (at + 1) as f32 * step);
                (start as usize..(end.ceil() as usize).min(SIDE))
                    .map(|i| (i, (end.min((i + 1) as f32) - start.max(i as f32)) / step))
                    .collect::<Vec<_>>()
            })
            .collect::<Vec<_>>()
    };
    let (columns, rows) = (spans(width), spans(height));
    let cells = rows
        .iter()
        .flat_map(|row| columns.iter().map(move |column| (row, column)));
    for (pixel, (row, column)) in image.pixels.iter_mut().zip(cells) {
        let alpha: f32 = row
            .iter()
            .flat_map(|(y, tall)| {
                column
                    .iter()
                    .map(move |(x, wide)| f32::from(MASK[y * SIDE + x]) * tall * wide)
            })
            .sum();
        *pixel = scaled(colour, (alpha / 255.).clamp(0., 1.));
    }
    image
}

/// Rasterizes the anti-aliased Close (`×`) glyph into a `width × height`
/// premultiplied ARGB image tinted with `colour`.
fn close_glyph_image(width: i32, height: i32, colour: u32) -> Image {
    let mut image = Image::new(width, height);
    if width <= 0 || height <= 0 {
        return image;
    }
    let scale = width.min(height) as f32 / BUTTON as f32;
    let half_width = 0.5 * scale;
    let arm = (5.0 * scale - half_width).max(0.0);
    let cx = width as f32 * 0.5;
    let cy = height as f32 * 0.5;
    for y in 0..height {
        let py = y as f32 + 0.5;
        let row = y as usize * width as usize;
        for x in 0..width {
            let px = x as f32 + 0.5;
            let d1 = segment_distance(px, py, cx - arm, cy - arm, cx + arm, cy + arm);
            let d2 = segment_distance(px, py, cx + arm, cy - arm, cx - arm, cy + arm);
            let coverage = (0.5 - (d1.min(d2) - half_width)).clamp(0.0, 1.0);
            if coverage > 0.0 {
                image.pixels[row + x as usize] = scaled(colour, coverage);
            }
        }
    }
    image
}

fn segment_distance(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let (dx, dy) = (bx - ax, by - ay);
    let len_sq = dx * dx + dy * dy;
    let t = if len_sq > 0.0 {
        (((px - ax) * dx + (py - ay) * dy) / len_sq).clamp(0.0, 1.0)
    } else {
        0.0
    };
    (px - (ax + t * dx)).hypot(py - (ay + t * dy))
}

#[cfg(test)]
mod tests {
    use super::*;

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

    #[test]
    fn the_agents_color_is_readable_on_every_titlebar_whatever_was_asked_for() {
        let grid = || {
            (0..=255_u8).step_by(51).flat_map(|r| {
                (0..=255_u8).step_by(51).flat_map(move |g| {
                    (0..=255_u8)
                        .step_by(51)
                        .map(move |b| u32::from_be_bytes([255, r, g, b]))
                })
            })
        };
        for canvas in grid() {
            let palette = Palette::from_canvas(canvas);
            for asked in grid().map(Some).chain([None]) {
                let agent = palette.agent(asked);
                assert!(contrast(agent, palette.surface) >= 3., "{asked:x?} on {canvas:#x}");
                assert!(asked == Some(agent) || [FRAME_AGENT, FRAME_AGENT_ON_LIGHT].contains(&agent));
            }
        }
    }

    #[test]
    fn the_agents_sign_is_the_shells_symbol_at_every_size() {
        const SMALL: &[u8; 256] = include_bytes!("../../assets/robot.alpha");
        assert!(agent_sign_image(0, 16, 0xffff_ffff).pixels.is_empty());
        let small = agent_sign_image(16, 16, 0xffff_ffff);
        for (pixel, alpha) in small.pixels.iter().zip(SMALL) {
            assert!((pixel >> 24).abs_diff(u32::from(*alpha)) <= 24, "{pixel:#x} {alpha}");
        }
        let ink = |image: &Image| {
            let total: u64 = image.pixels.iter().map(|pixel| u64::from(pixel >> 24)).sum();
            total as f64 / (255. * image.pixels.len() as f64)
        };
        for (width, height) in [(20, 20), (24, 24), (25, 24), (28, 28), (32, 32), (48, 48)] {
            let image = agent_sign_image(width, height, 0xffff_ffff);
            assert!((ink(&image) - ink(&small)).abs() < 0.002, "{width} × {height}");
            assert!(
                image.pixels.iter().any(|pixel| pixel >> 24 >= 250),
                "{width} × {height}"
            );
        }
    }

    #[test]
    fn close_glyph_is_symmetric_and_anti_aliased_across_scales() {
        assert_eq!(close_glyph_image(0, 20, 0xffff_ffff).pixels.len(), 0);
        for side in [20, 25, 30, 40, 60] {
            let glyph = close_glyph_image(side, side, 0xffe5_e5e5);
            let mut has_aa = false;
            for y in 0..side {
                for x in 0..side {
                    let p = glyph.pixel(x, y).unwrap();
                    assert_eq!(p, glyph.pixel(side - 1 - x, y).unwrap(), "h-sym at {side}: ({x},{y})");
                    assert_eq!(p, glyph.pixel(x, side - 1 - y).unwrap(), "v-sym at {side}: ({x},{y})");
                    assert_eq!(p, glyph.pixel(y, x).unwrap(), "diag-sym at {side}: ({x},{y})");
                    let alpha = p >> 24;
                    if alpha > 0 && alpha < 255 {
                        has_aa = true;
                    }
                }
            }
            assert!(has_aa, "expected anti-aliased edge pixels at size {side}");
            assert_eq!(
                glyph.pixel(side / 2, side / 2).unwrap() >> 24,
                255,
                "opaque center at {side}"
            );
            assert_eq!(glyph.pixel(1, 1), Some(0), "clean outer margin at {side}");
        }
    }
}
