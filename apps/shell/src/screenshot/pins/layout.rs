// SPDX-License-Identifier: MIT
use crowbar_theme::typography::TextSize;
use gpui::{Bounds, Pixels, Point, Size, point, px, size};

#[derive(Clone, Copy)]
pub(super) struct Placement {
    pub(super) origin: Point<Pixels>,
    pub(super) zoom: f32,
}

impl Placement {
    pub(super) fn new(natural: Size<Pixels>, display: Size<Pixels>, bar: f32, occupied: &[Bounds<Pixels>]) -> Self {
        let zoom = (0.4 * (display.width / natural.width).min(display.height / natural.height)).clamp(0.25, 1.);
        let mut place = Self {
            origin: Point::default(),
            zoom,
        };
        let extent = place.bounds(natural).size;
        let right = (display.width - extent.width).max(px(0.));
        let bottom = (display.height - extent.height).max(px(0.));
        let start = point(px(16.).min(right), px(bar + 16.).min(bottom));
        let xs = std::iter::once(start.x)
            .chain(occupied.iter().map(|b| b.right() + px(12.)))
            .chain([px(0.), right]);
        let ys = std::iter::once(start.y)
            .chain(occupied.iter().map(|b| b.bottom() + px(12.)))
            .chain([px(0.), bottom]);
        for y in ys.filter(|y| *y <= bottom) {
            for x in xs.clone().filter(|x| *x <= right) {
                let candidate = Bounds::new(point(x, y), extent);
                if occupied.iter().all(|b| !candidate.intersects(&b.dilate(px(8.)))) {
                    place.origin = candidate.origin;
                    return place;
                }
            }
        }
        let step = px(32. * (occupied.len() % 9) as f32);
        place.origin = point((start.x + step).min(right), (start.y + step).min(bottom));
        place
    }

    pub(super) fn bounds(self, natural: Size<Pixels>) -> Bounds<Pixels> {
        Bounds::new(self.origin, natural.map(|n| (n * self.zoom).round().max(px(1.))))
    }

    pub(super) fn keep_visible(&mut self, natural: Size<Pixels>, display: Size<Pixels>) {
        let extent = self.bounds(natural).size;
        let limit = |at: Pixels, length: Pixels, space: Pixels| {
            let visible = px(48.).min(length).min(space);
            at.round().clamp(visible - length, space - visible)
        };
        self.origin.x = limit(self.origin.x, extent.width, display.width);
        self.origin.y = limit(self.origin.y, extent.height, display.height);
    }

    pub(super) fn zoom_at(&mut self, at: Point<Pixels>, zoom: f32, natural: Size<Pixels>, display: Size<Pixels>) {
        let zoom = zoom.clamp(0.25, 2.);
        self.origin = at - (at - self.origin) * (zoom / self.zoom);
        self.zoom = zoom;
        self.keep_visible(natural, display);
    }
}

pub(super) const CONTROL: f32 = 28.;
pub(super) const CONTROL_GAP: f32 = 2.;
pub(super) const CONTROLS_INSET: f32 = 3.;
const CONTROL_LABELS: f32 = 152.;
const CONTROLS_EDGE: f32 = 2. * (CONTROLS_INSET + 1.);

pub(super) fn controls(card: Bounds<Pixels>, display: Size<Pixels>, text: TextSize) -> Bounds<Pixels> {
    let gaps = 4. * CONTROL_GAP;
    let width = px(CONTROL + CONTROLS_EDGE + gaps + text.grow(CONTROL_LABELS)).min(display.width);
    let height = px(text.grow(CONTROL) + CONTROLS_EDGE).min(display.height);
    let left = card.left().clamp(px(0.), display.width - width);
    let top = if card.top() >= height {
        card.top() - height
    } else if card.bottom() + height <= display.height {
        card.bottom()
    } else {
        px(0.)
    };
    Bounds::new(point(left, top), size(width, height))
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn moving_and_scaling_keep_a_visible_grip_and_the_controls_in_reach(
            (width, height) in (1u16..8192, 1u16..8192),
            (image_w, image_h) in (1u16..16384, 1u16..16384),
            (x, y) in (any::<i16>(), any::<i16>()),
            factor in 0f32..4.,
            stop in 0..TextSize::STOPS.len(),
        ) {
            let display = size(px(f32::from(width)), px(f32::from(height)));
            let natural = size(px(f32::from(image_w)), px(f32::from(image_h)));
            let mut place = Placement::new(natural, display, 24., &[]);
            prop_assert!((0.25..=1.).contains(&place.zoom));
            place.origin = point(px(f32::from(x)), px(f32::from(y)));
            place.keep_visible(natural, display);
            let at = place.bounds(natural).center();
            place.zoom_at(at, factor, natural, display);
            prop_assert!((0.25..=2.).contains(&place.zoom));
            let frame = Bounds::new(Point::default(), display);
            let card = place.bounds(natural);
            let visible = frame.intersect(&card);
            prop_assert!(card.size.width >= px(1.) && card.size.height >= px(1.));
            prop_assert!(visible.size.width >= px(48.).min(display.width).min(card.size.width));
            prop_assert!(visible.size.height >= px(48.).min(display.height).min(card.size.height));
            let bar = controls(card, display, TextSize::STOPS[stop]);
            prop_assert_eq!(bar.intersect(&frame), bar);
            prop_assert!(visible.intersects(&bar.dilate(px(1.))));
        }
    }

    #[test]
    fn four_large_pictures_fit_around_one_another_before_any_needs_to_overlap() {
        let display = size(px(800.), px(600.));
        let mut occupied = Vec::new();
        for _ in 0..4 {
            let place = Placement::new(display, display, 28., &occupied);
            let card = place.bounds(display);
            assert!(occupied.iter().all(|other| !card.intersects(other)));
            assert_eq!(card.intersect(&Bounds::new(Point::default(), display)), card);
            occupied.push(card);
        }
        assert_eq!(occupied[0].origin, point(px(16.), px(44.)));
    }
}
