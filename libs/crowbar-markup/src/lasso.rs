// SPDX-License-Identifier: MIT
use tiny_skia::Point;

type Position = (f64, f64);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PixelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl PixelRect {
    pub fn fits_inside(self, width: u32, height: u32) -> bool {
        self.width > 0
            && self.height > 0
            && self.width <= width.saturating_sub(self.x)
            && self.height <= height.saturating_sub(self.y)
    }

    pub fn sample_bgra(self, pixels: &[u8], at: Point) -> Option<u32> {
        if self.width == 0
            || self.height == 0
            || (u64::from(self.width) * u64::from(self.height)).checked_mul(4) != Some(pixels.len() as u64)
        {
            return None;
        }
        let x = (at.x as u32).saturating_sub(self.x).min(self.width - 1);
        let y = (at.y as u32).saturating_sub(self.y).min(self.height - 1);
        let offset = (y as usize * self.width as usize + x as usize) * 4;
        let bgra = pixels.get(offset..offset + 4)?;
        (bgra[3] != 0).then(|| u32::from_be_bytes([0, bgra[2], bgra[1], bgra[0]]))
    }
}

/// Maps a resized preview to logical coordinates before a lasso is rasterized.
#[derive(Clone, Copy)]
pub struct LassoView {
    pub logical_size: Position,
    pub size: Point,
}

fn measured((width, height): Position) -> bool {
    width.is_finite() && width > 0. && height.is_finite() && height > 0.
}

impl LassoView {
    fn measured(self) -> bool {
        measured(self.logical_size) && measured((self.size.x.into(), self.size.y.into()))
    }

    pub fn logical(self, point: Point) -> Position {
        if !self.measured() {
            return (0., 0.);
        }
        let map = |value: f32, extent: f32, logical: f64| {
            (f64::from(value) * logical / f64::from(extent.max(1.))).clamp(0., logical)
        };
        (
            map(point.x, self.size.x, self.logical_size.0),
            map(point.y, self.size.y, self.logical_size.1),
        )
    }

    pub fn screen(self, point: Position) -> Point {
        if !self.measured() {
            return Point::zero();
        }
        let sx = self.size.x / self.logical_size.0 as f32;
        let sy = self.size.y / self.logical_size.1 as f32;
        Point::from_xy(
            (point.0 as f32 * sx).clamp(0., self.size.x),
            (point.1 as f32 * sy).clamp(0., self.size.y),
        )
    }

    pub fn bounds(self, region: Region) -> (f32, f32, f32, f32) {
        let a = self.screen(region.start);
        let b = self.screen(region.end);
        (a.x.min(b.x), a.y.min(b.y), a.x.max(b.x), a.y.max(b.y))
    }
}

/// Opposite corners in logical coordinates relative to the displayed image.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub start: Position,
    pub end: Position,
}

impl Region {
    pub fn contains(self, position: Position) -> bool {
        let (a, b) = (self.start, self.end);
        (a.0.min(b.0)..a.0.max(b.0)).contains(&position.0) && (a.1.min(b.1)..a.1.max(b.1)).contains(&position.1)
    }

    pub fn size(self) -> Position {
        ((self.end.0 - self.start.0).abs(), (self.end.1 - self.start.1).abs())
    }

    /// Clip to the image, including partially covered edge pixels.
    pub fn pixels(self, logical_size: Position, (w, h): (u32, u32)) -> Option<PixelRect> {
        let Self { start, end } = self;
        let (x, width) = pixel_span(start.0, end.0, logical_size.0, w)?;
        let (y, height) = pixel_span(start.1, end.1, logical_size.1, h)?;
        Some(PixelRect { x, y, width, height })
    }
}

fn pixel_span(a: f64, b: f64, logical_extent: f64, pixels: u32) -> Option<(u32, u32)> {
    if !logical_extent.is_finite() || logical_extent <= 0. || !a.is_finite() || !b.is_finite() {
        return None;
    }
    let lo = a.min(b).clamp(0.0, logical_extent);
    let hi = a.max(b).clamp(0.0, logical_extent);
    if lo >= hi {
        return None;
    }
    let start = (lo * f64::from(pixels) / logical_extent).floor() as u32;
    let end = ((hi * f64::from(pixels) / logical_extent).ceil() as u32).min(pixels);
    (start < end).then(|| (start, end - start))
}

#[derive(Clone, Copy, Default)]
pub enum Aspect {
    #[default]
    Free,
    Square,
    Portrait,
    Wide,
}

impl Aspect {
    pub fn label(self) -> &'static str {
        match self {
            Self::Free => "Free",
            Self::Square => "1:1",
            Self::Portrait => "3:4",
            Self::Wide => "16:9",
        }
    }

    pub fn cycle(&mut self, reverse: bool) {
        let ratios = [Self::Free, Self::Square, Self::Portrait, Self::Wide];
        *self = ratios[(*self as usize + if reverse { 3 } else { 1 }) % ratios.len()];
    }

    pub fn end(self, start: Position, end: Position, size: Position) -> Position {
        self.constrained_end(start, end, size, f64::max)
    }

    pub fn nudged_end(self, start: Position, end: Position, size: Position, horizontal: bool) -> Position {
        self.constrained_end(start, end, size, |x, y| if horizontal { x } else { y })
    }

    fn constrained_end(
        self,
        start: Position,
        end: Position,
        (w, h): Position,
        choose_width: impl FnOnce(f64, f64) -> f64,
    ) -> Position {
        if !measured((w, h)) {
            return start;
        }
        let (dx, dy) = (end.0.clamp(0., w) - start.0, end.1.clamp(0., h) - start.1);
        let ratio = match self {
            Self::Free => return (start.0 + dx, start.1 + dy),
            Self::Square => 1.,
            Self::Portrait => 0.75,
            Self::Wide => 16. / 9.,
        };
        let space_x = if dx < 0. { start.0 } else { w - start.0 };
        let space_y = if dy < 0. { start.1 } else { h - start.1 };
        let length = choose_width(dx.abs(), dy.abs() * ratio)
            .min(space_x)
            .min(space_y * ratio);
        (start.0 + length.copysign(dx), start.1 + (length / ratio).copysign(dy))
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// A renderable crop contains at least one pixel and both exclusive edges fit, even for overflowing inputs.
    #[kani::proof]
    fn valid_crops_are_exactly_nonempty_subrectangles() {
        let r = PixelRect {
            x: kani::any(),
            y: kani::any(),
            width: kani::any(),
            height: kani::any(),
        };
        let width: u32 = kani::any();
        let height: u32 = kani::any();
        let right = u64::from(r.x) + u64::from(r.width);
        let bottom = u64::from(r.y) + u64::from(r.height);
        let inside = r.width != 0 && r.height != 0 && right <= u64::from(width) && bottom <= u64::from(height);
        assert_eq!(r.fits_inside(width, height), inside);
    }
}
