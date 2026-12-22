// SPDX-License-Identifier: MIT
//! Where the person's round picture is in what is recorded.

use crowbar_protocol::recorder::Bubble;
use gpui::{Bounds, Pixels, Point, Size, point, px, size};

const USUAL: f32 = 200.;
const LEAST: f32 = 72.;
const MOST: f32 = 480.;
/// How far a new bubble is from the corner.
const MARGIN: f32 = 24.;

/// A bubble's place, kept as its share of the room beside it, so that it stays in a window that
/// takes another size and in the corner it was put in.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Spot {
    across: f32,
    down: f32,
    side: f32,
}

fn share(at: f32, room: f32) -> f32 {
    if room > 0. { (at / room).clamp(0., 1.) } else { 0.5 }
}

impl Spot {
    /// A new one in the bottom right corner of an area of this size.
    pub(crate) fn new(area: Size<Pixels>) -> Self {
        let mut spot = Self {
            across: 1.,
            down: 1.,
            side: USUAL,
        };
        let [width, height] = [area.width, area.height].map(f32::from);
        spot.side = USUAL.min(width.min(height) / 3.).max(LEAST);
        let bounds = spot.bounds(area);
        spot.move_to(bounds.origin - point(px(MARGIN), px(MARGIN)), area);
        spot
    }

    /// The square around it from the top left of the area, in whole pixels.
    pub(crate) fn bounds(self, area: Size<Pixels>) -> Bounds<Pixels> {
        let [width, height] = [area.width, area.height].map(|length| f32::from(length).floor().max(1.));
        let side = self.side.min(width).min(height).floor().max(1.);
        let at = |share: f32, length: f32| px((share * (length - side)).round());
        Bounds::new(
            point(at(self.across, width), at(self.down, height)),
            size(px(side), px(side)),
        )
    }

    /// Puts its top left there, or as near as the area lets it.
    pub(crate) fn move_to(&mut self, at: Point<Pixels>, area: Size<Pixels>) {
        let room = area - self.bounds(area).size;
        self.across = share(at.x.into(), room.width.into());
        self.down = share(at.y.into(), room.height.into());
    }

    /// Makes it this wide about its middle, as far as the area lets it.
    pub(crate) fn resize(&mut self, side: Pixels, area: Size<Pixels>) {
        let middle = self.bounds(area).center();
        let most = MOST.min(area.width.into()).min(area.height.into()).max(1.);
        self.side = f32::from(side).clamp(LEAST.min(most), most);
        let half = self.bounds(area).size.width / 2.;
        self.move_to(middle - point(half, half), area);
    }

    pub(crate) fn bubble(self, area: Size<Pixels>) -> Bubble {
        let whole = |length: Pixels| f32::from(length).round() as i32;
        let bounds = self.bounds(area);
        Bubble {
            x: whole(bounds.origin.x),
            y: whole(bounds.origin.y),
            side: whole(bounds.size.width),
            of: [area.width, area.height].map(|length| whole(length.floor()).max(1)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn areas() -> impl Strategy<Value = Size<Pixels>> {
        (1..5000_u32, 1..3000_u32).prop_map(|(width, height)| size(px(width as f32), px(height as f32)))
    }

    proptest! {
        #[test]
        fn a_bubble_stays_in_the_area_however_it_is_moved_and_whatever_size_that_takes(
            areas in prop::collection::vec(areas(), 1..8),
            moves in prop::collection::vec((-9000. ..9000_f32, -9000. ..9000_f32, 0. ..2000_f32), 8),
        ) {
            let mut spot = Spot::new(areas[0]);
            for (area, (x, y, side)) in areas.into_iter().zip(moves) {
                for act in 0..3 {
                    match act {
                        0 => {}
                        1 => spot.move_to(point(px(x), px(y)), area),
                        _ => spot.resize(px(side), area),
                    }
                    let Bubble { x, y, side, of } = spot.bubble(area);
                    prop_assert!(side >= 1 && x >= 0 && y >= 0);
                    prop_assert!(x + side <= of[0] && y + side <= of[1], "{x},{y} {side} of {of:?}");
                }
            }
        }

        #[test]
        fn a_bubble_goes_where_it_is_put_and_grows_about_its_middle(
            area in (700..5000_u32, 700..3000_u32), along in 0. ..1_f32, down in 0. ..1_f32, side in 72. ..480_f32,
        ) {
            let area = size(px(area.0 as f32), px(area.1 as f32));
            let mut spot = Spot::new(area);
            spot.resize(px(200.), area);
            let room = area - size(px(200.), px(200.));
            let at = point(room.width * along, room.height * down);
            spot.move_to(at, area);
            let put = spot.bounds(area);
            prop_assert!((put.origin.x - at.x).abs() <= px(1.) && (put.origin.y - at.y).abs() <= px(1.));
            spot.resize(px(side), area);
            let grown = spot.bounds(area);
            let whole = Bounds::new(Point::default(), area);
            let wanted = Bounds::centered_at(put.center(), grown.size);
            if whole.contains(&wanted.origin) && whole.contains(&wanted.bottom_right()) {
                prop_assert!((grown.center().x - put.center().x).abs() <= px(1.5));
                prop_assert!((grown.center().y - put.center().y).abs() <= px(1.5));
            }
        }
    }

    #[test]
    fn a_new_bubble_is_in_the_bottom_right_corner() {
        let bounds = Spot::new(size(px(1280.), px(960.))).bounds(size(px(1280.), px(960.)));
        assert_eq!(bounds.size, size(px(200.), px(200.)));
        assert_eq!(bounds.bottom_right(), point(px(1256.), px(936.)));
        let small = size(px(60.), px(40.));
        assert_eq!(Spot::new(small).bounds(small).size, size(px(40.), px(40.)));
    }
}
