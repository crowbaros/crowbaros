use super::{Element, FRAME_WIDTH};
use crate::{
    geometry::Rect,
    image::{Image, over, scaled},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Edge {
    Start,
    Middle,
    End,
}

impl Edge {
    fn distance(self, pixel: i32, edge: i32) -> f32 {
        match self {
            Self::Start => (edge - pixel) as f32 - 0.5,
            Self::End => (pixel - edge) as f32 + 0.5,
            Self::Middle => f32::NEG_INFINITY,
        }
    }

    fn size(self, extent: i32) -> i32 {
        match self {
            Self::Middle => 1,
            Self::Start | Self::End => extent,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Tile {
    x: Edge,
    y: Edge,
    inside: (i32, i32),
    outside: (i32, i32),
    radius: i32,
    shadow: i32,
    strength: u8,
    colour: u32,
    surface: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) struct FrameStyle {
    pub(crate) border: i32,
    pub(crate) radius: i32,
    pub(crate) shadow: i32,
}

impl Default for FrameStyle {
    fn default() -> Self {
        Self {
            border: FRAME_WIDTH,
            radius: 0,
            shadow: 0,
        }
    }
}

impl FrameStyle {
    pub(crate) fn decorate(self, outer: Rect, height: i32, colour: u32, surface: u32, elements: &mut Vec<Element>) {
        use Edge::{End, Middle, Start};
        let margin = self.border + self.shadow;
        let right = outer.x + outer.width;
        let bottom = outer.y + outer.height;
        let cap = self.radius + margin;
        let bar = height + margin;
        let left = outer.x - margin;
        let top = outer.y - margin;
        let mut piece = |x, y, rect: Rect| {
            if rect.is_empty() {
                return;
            }
            let offsets = |inset| {
                let dx = match x {
                    Start => outer.x - rect.x - inset,
                    Middle => 0,
                    End => right - rect.x + inset,
                };
                let dy = match y {
                    Start => outer.y - rect.y - inset,
                    Middle => 0,
                    End => bottom - rect.y + inset,
                };
                (dx, dy)
            };
            let tile = Tile {
                x,
                y,
                inside: offsets(0),
                outside: offsets(self.border),
                radius: self.radius,
                shadow: self.shadow,
                strength: (6 * self.shadow) as u8,
                colour,
                surface,
            };
            elements.push(Element::Frame { rect, tile });
        };
        piece(Start, Start, Rect::new(left, top, cap, bar));
        piece(
            Middle,
            Start,
            Rect::new(outer.x + self.radius, top, outer.width - 2 * self.radius, bar),
        );
        piece(End, Start, Rect::new(right - self.radius, top, cap, bar));
        for (edge, x) in [(Start, left), (End, right)] {
            piece(
                edge,
                Middle,
                Rect::new(x, outer.y + height, margin, outer.height - height),
            );
            piece(edge, End, Rect::new(x, bottom, margin, margin));
        }
        piece(Middle, End, Rect::new(outer.x, bottom, outer.width, margin));
    }
}

impl Tile {
    pub(crate) fn rescale(&mut self, rect: Rect, scale: impl Fn(Rect) -> Rect) {
        let offset = |(dx, dy)| {
            let scaled = scale(Rect::new(rect.x, rect.y, dx, dy));
            (scaled.width, scaled.height)
        };
        self.inside = offset(self.inside);
        self.outside = offset(self.outside);
        let shape = scale(Rect::new(0, 0, self.radius, self.shadow));
        self.radius = shape.width;
        self.shadow = shape.height;
    }

    pub(crate) fn size(self, rect: Rect) -> (i32, i32) {
        (self.x.size(rect.width), self.y.size(rect.height))
    }

    pub(crate) fn fallback(self, rect: Rect) -> [(Rect, u32); 2] {
        let bounds = |(x, y)| {
            let span = |edge, start, length, cut| match edge {
                Edge::Start => (start + cut, length - cut),
                Edge::Middle => (start, length),
                Edge::End => (start, cut),
            };
            let (left, width) = span(self.x, rect.x, rect.width, x);
            let (top, height) = span(self.y, rect.y, rect.height, y);
            Rect::new(left, top, width, height)
        };
        [(bounds(self.outside), self.colour), (bounds(self.inside), self.surface)]
    }

    pub(crate) fn image(self, (width, height): (i32, i32)) -> Image {
        let mut image = Image::new(width, height);
        let radius = self.radius as f32;
        let shadow = self.shadow as f32;
        let border = self.inside.1.abs_diff(self.outside.1) as f32;
        let outer_radius = if radius > 0. { radius + border } else { 0. };
        for (index, pixel) in image.pixels.iter_mut().enumerate() {
            let x = index as i32 % width;
            let y = index as i32 / width;
            let distance = |(dx, dy), radius: f32| {
                let side = self.x.distance(x, dx);
                let edge = self.y.distance(y, dy);
                if self.y == Edge::Start && radius > 0. {
                    let (a, b) = (side + radius, edge + radius);
                    a.max(0.).hypot(b.max(0.)) + a.max(b).min(0.) - radius
                } else {
                    side.max(edge)
                }
            };
            let outside = distance(self.outside, outer_radius);
            if shadow > 0. {
                let fade = if self.y == Edge::End {
                    self.x
                        .distance(x, self.outside.0)
                        .max(0.)
                        .hypot(self.y.distance(y, self.outside.1).max(0.))
                } else {
                    outside
                };
                let weight = (1. - fade / shadow).clamp(0., 1.);
                *pixel = ((f32::from(self.strength) * weight * weight).round() as u32) << 24;
            }
            let coverage = |d: f32| (0.5 - d).clamp(0., 1.);
            if self.inside != self.outside {
                *pixel = over(scaled(self.colour, coverage(outside)), *pixel);
            }
            *pixel = over(scaled(self.surface, coverage(distance(self.inside, radius))), *pixel);
        }
        image
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::frame::HEIGHT;

    #[test]
    fn frame_materials_have_bounded_textures_and_an_opaque_fallback_at_each_scale() {
        for border in 0..=2 {
            for scale in (120..=360).step_by(30) {
                let pixels = |rect| crate::scene::scale_rect(rect, scale);
                let mut pieces = Vec::new();
                let outer = Rect::new(29, 31, 10000, 6000);
                let style = FrameStyle {
                    border,
                    radius: 14,
                    shadow: 12,
                };
                style.decorate(outer, HEIGHT, 0xff99_aaee, 0xff22_3344, &mut pieces);
                let bar = pixels(Rect::new(outer.x, outer.y, outer.width, HEIGHT));
                let mut filled = 0;
                for element in pieces {
                    let Element::Frame { rect, mut tile } = element else {
                        panic!()
                    };
                    tile.rescale(rect, pixels);
                    let rect = pixels(rect);
                    let (w, h) = tile.size(rect);
                    assert!(w <= 84 && h <= 132, "{w} × {h}");
                    let [(rim, ink), (fill, surface)] = tile.fallback(rect);
                    assert_eq!((ink, surface), (0xff99_aaee, 0xff22_3344));
                    assert!(rim.is_empty() || rim.intersection(&rect) == rim);
                    if !fill.is_empty() {
                        assert_eq!(fill.intersection(&bar), fill);
                        assert_eq!(fill.intersection(&rim), fill);
                        filled += fill.width * fill.height;
                    }
                }
                assert_eq!(filled, bar.width * bar.height);
            }
        }
    }
}
