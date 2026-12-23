//! Rectangles and regions in surface coordinates.

/// A rectangle: its top-left corner and its size. A rectangle with no area
/// holds no point.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
}

impl Rect {
    pub const fn new(x: i32, y: i32, width: i32, height: i32) -> Self {
        Rect { x, y, width, height }
    }

    pub fn is_empty(&self) -> bool {
        self.width <= 0 || self.height <= 0
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        !self.is_empty()
            && x >= self.x
            && y >= self.y
            && i64::from(x) < i64::from(self.x) + i64::from(self.width)
            && i64::from(y) < i64::from(self.y) + i64::from(self.height)
    }

    /// The smallest rectangle holding both, or the other one if this is
    /// empty.
    pub fn union(&self, other: &Rect) -> Rect {
        if self.is_empty() {
            return *other;
        }
        if other.is_empty() {
            return *self;
        }
        let left = self.x.min(other.x);
        let top = self.y.min(other.y);
        let right = (i64::from(self.x) + i64::from(self.width)).max(i64::from(other.x) + i64::from(other.width));
        let bottom = (i64::from(self.y) + i64::from(self.height)).max(i64::from(other.y) + i64::from(other.height));
        Rect::new(
            left,
            top,
            (right - i64::from(left)).min(i64::from(i32::MAX)) as i32,
            (bottom - i64::from(top)).min(i64::from(i32::MAX)) as i32,
        )
    }

    /// The part both hold, which is empty where they do not meet.
    pub fn intersection(&self, other: &Rect) -> Rect {
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right = (i64::from(self.x) + i64::from(self.width)).min(i64::from(other.x) + i64::from(other.width));
        let bottom = (i64::from(self.y) + i64::from(self.height)).min(i64::from(other.y) + i64::from(other.height));
        if self.is_empty() || other.is_empty() || right <= left || bottom <= top {
            return Rect::default();
        }
        Rect::new(left as i32, top as i32, (right - left) as i32, (bottom - top) as i32)
    }

    /// Whether they share any point.
    pub fn overlaps(&self, other: &Rect) -> bool {
        !self.intersection(other).is_empty()
    }

    /// The point nearest to a place, no farther right or down than the
    /// corner of the last pixel. A rectangle with no area gives its corner.
    pub(crate) fn nearest_point(&self, x: f64, y: f64) -> (f64, f64) {
        let within = |at: f64, start: i32, length: i32| {
            let last = i64::from(start) + i64::from(length.max(1)) - 1;
            at.clamp(f64::from(start), last as f64)
        };
        (within(x, self.x, self.width), within(y, self.y, self.height))
    }

    pub fn translated(&self, dx: i32, dy: i32) -> Rect {
        Rect::new(
            self.x.saturating_add(dx),
            self.y.saturating_add(dy),
            self.width,
            self.height,
        )
    }
}

#[derive(Clone, Copy)]
pub(crate) struct TreePlacement {
    origin: (i32, i32),
    offset: (i64, i64),
    resize: Option<Resize>,
}

#[derive(Clone, Copy)]
struct Resize {
    source: (i32, i32),
    target: (i32, i32),
}

impl TreePlacement {
    pub(crate) fn new(origin: (i32, i32)) -> Self {
        Self {
            origin,
            offset: (0, 0),
            resize: None,
        }
    }

    pub(crate) fn resized(mut self, source: (i32, i32), target: (i32, i32)) -> Self {
        if source.0 > 0 && source.1 > 0 && source != target {
            self.resize = Some(Resize { source, target });
        }
        self
    }

    pub(crate) fn child(self, position: (i32, i32)) -> Self {
        Self {
            offset: (
                self.offset.0 + i64::from(position.0),
                self.offset.1 + i64::from(position.1),
            ),
            ..self
        }
    }

    pub(crate) fn rect(self, size: (i32, i32)) -> Rect {
        let (x, y) = self.offset;
        let Some(Resize { source, target }) = self.resize else {
            return Rect::new(
                (i64::from(self.origin.0) + x).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                (i64::from(self.origin.1) + y).clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                size.0,
                size.1,
            );
        };
        let span = |origin: i32, start: i64, length: i32, from: i32, to: i32| {
            let edge = |offset: i64| {
                let pixel = (i128::from(offset) * i128::from(to)).div_euclid(i128::from(from));
                (i128::from(origin) + pixel).clamp(i128::from(i32::MIN), i128::from(i32::MAX)) as i32
            };
            let left = edge(start);
            (left, edge(start + i64::from(length)).saturating_sub(left))
        };
        let (left, width) = span(self.origin.0, x, size.0, source.0, target.0);
        let (top, height) = span(self.origin.1, y, size.1, source.1, target.1);
        Rect::new(left, top, width, height)
    }
}

impl Rect {
    pub(crate) fn source_point(self, size: (i32, i32), local: (f64, f64)) -> (f64, f64) {
        if self.is_empty() || size == (self.width, self.height) {
            return local;
        }
        (
            local.0 * f64::from(size.0) / f64::from(self.width),
            local.1 * f64::from(size.1) / f64::from(self.height),
        )
    }
}

/// The most rectangles one region may be built from.
pub const MAX_REGION_OPERATIONS: usize = 256;

/// A region: rectangles added and subtracted, in order. A point is in the
/// region if the last operation whose rectangle holds it was an addition.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Region {
    operations: Vec<(bool, Rect)>,
}

impl Region {
    /// Adds or subtracts a rectangle. Returns false, and changes nothing, if
    /// the region already holds [`MAX_REGION_OPERATIONS`] of them.
    pub fn apply(&mut self, add: bool, rect: Rect) -> bool {
        if self.operations.len() >= MAX_REGION_OPERATIONS {
            return false;
        }
        if !rect.is_empty() {
            self.operations.push((add, rect));
        }
        true
    }

    pub fn contains(&self, x: i32, y: i32) -> bool {
        self.operations
            .iter()
            .rev()
            .find(|(_, rect)| rect.contains(x, y))
            .is_some_and(|(add, _)| *add)
    }

    pub(crate) fn has_covering_rect(&self, area: Rect) -> bool {
        for (add, rect) in self.operations.iter().rev() {
            if *add && rect.intersection(&area) == area {
                return !area.is_empty();
            }
            if !add && rect.overlaps(&area) {
                return false;
            }
        }
        false
    }

    /// The region that holds every point of a rectangle.
    #[cfg(any(test, feature = "test-support"))]
    pub fn of(rect: Rect) -> Self {
        let mut region = Region::default();
        region.apply(true, rect);
        region
    }
}

pub(crate) fn intersects(a: &Rect, b: &Rect) -> bool {
    !a.is_empty()
        && !b.is_empty()
        && i64::from(a.x) < i64::from(b.x) + i64::from(b.width)
        && i64::from(b.x) < i64::from(a.x) + i64::from(a.width)
        && i64::from(a.y) < i64::from(b.y) + i64::from(b.height)
        && i64::from(b.y) < i64::from(a.y) + i64::from(a.height)
}

/// Subtracts `cover` from `piece`, appending up to four non-overlapping
/// remaining sub-rectangles to `out`.
pub(crate) fn subtract_rect(piece: Rect, cover: Rect, out: &mut Vec<Rect>) {
    let inter = piece.intersection(&cover);
    if inter.is_empty() {
        out.push(piece);
        return;
    }
    let px2 = piece.x.saturating_add(piece.width);
    let py2 = piece.y.saturating_add(piece.height);
    let ix2 = inter.x.saturating_add(inter.width);
    let iy2 = inter.y.saturating_add(inter.height);
    if inter.y > piece.y {
        out.push(Rect::new(piece.x, piece.y, piece.width, inter.y - piece.y));
    }
    if iy2 < py2 {
        out.push(Rect::new(piece.x, iy2, piece.width, py2 - iy2));
    }
    if inter.x > piece.x {
        out.push(Rect::new(piece.x, inter.y, inter.x - piece.x, inter.height));
    }
    if ix2 < px2 {
        out.push(Rect::new(ix2, inter.y, px2 - ix2, inter.height));
    }
}

#[cfg(kani)]
mod proofs {
    use super::*;

    /// Contract: on the horizontal axis, whose sum the vertical one shares,
    /// the nearest point is computed without a panic, is on a pixel of the
    /// rectangle, and is the place itself where the rectangle holds it.
    /// Domain: every start and positive length, and every place that is a
    /// number, on that axis.
    /// Assumptions / bounds: a positive length; no unwind bounds or stubs.
    #[kani::proof]
    fn nearest_point_is_inside() {
        let (start, length): (i32, i32) = kani::any();
        let at: f64 = kani::any();
        kani::assume(length > 0 && !at.is_nan());
        let (near, _) = Rect::new(start, 0, length, 1).nearest_point(at, 0.0);
        let first = f64::from(start);
        let last = (i64::from(start) + i64::from(length) - 1) as f64;
        assert!(first <= near && near <= last);
        assert!(near == at || at < first || at > last);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rectangle_holds_its_own_points_and_no_others() {
        let rect = Rect::new(10, 20, 3, 2);
        assert!(rect.contains(10, 20) && rect.contains(12, 21));
        assert!(!rect.contains(13, 20) && !rect.contains(10, 22) && !rect.contains(9, 20));
        assert!(!Rect::new(0, 0, 0, 5).contains(0, 0));
        assert!(Rect::new(i32::MAX - 1, 0, i32::MAX, 1).contains(i32::MAX, 0));
    }

    #[test]
    fn a_later_subtraction_wins_over_an_earlier_addition() {
        let mut region = Region::of(Rect::new(0, 0, 100, 100));
        region.apply(false, Rect::new(40, 40, 20, 20));
        assert!(region.contains(10, 10));
        assert!(!region.contains(50, 50));
        region.apply(true, Rect::new(45, 45, 5, 5));
        assert!(region.contains(47, 47));
    }

    #[test]
    fn a_covering_rectangle_must_have_no_holes_in_the_area() {
        let area = Rect::new(0, 0, 100, 100);
        let mut region = Region::of(Rect::new(-10, -10, 120, 120));
        region.apply(false, Rect::new(100, 10, 5, 5));
        assert!(region.has_covering_rect(area));
        region.apply(false, Rect::new(50, 50, 1, 1));
        assert!(!region.has_covering_rect(area));
        region.apply(true, Rect::new(0, 0, 50, 100));
        assert!(!region.has_covering_rect(area));
        region.apply(true, area);
        assert!(region.has_covering_rect(area));
    }

    #[test]
    fn a_region_has_a_bounded_number_of_operations() {
        let mut region = Region::default();
        for i in 0..MAX_REGION_OPERATIONS {
            assert!(region.apply(true, Rect::new(i as i32, 0, 1, 1)));
        }
        assert!(!region.apply(true, Rect::new(0, 0, 1, 1)));
    }

    #[test]
    fn a_union_covers_both() {
        let union = Rect::new(0, 0, 10, 10).union(&Rect::new(20, 5, 10, 10));
        assert_eq!(union, Rect::new(0, 0, 30, 15));
        assert_eq!(Rect::default().union(&Rect::new(1, 2, 3, 4)), Rect::new(1, 2, 3, 4));
    }

    #[test]
    fn a_point_is_kept_on_the_displays_wherever_they_are_placed() {
        let places = [i32::MIN, -1_000_000, 0, 1_000_000, i32::MAX - 1919, i32::MAX];
        let rects = || {
            places
                .into_iter()
                .flat_map(move |x| places.map(|y| Rect::new(x, y, 1920, 1080)))
        };
        for (a, b) in rects().flat_map(|a| rects().map(move |b| (a, b))) {
            for (x, y) in [(f64::MIN, f64::MAX), (0.0, 0.5), (f64::MAX, f64::MIN)] {
                let (x, y) = a.union(&b).nearest_point(x, y);
                let end = |at: i32, length: i32| f64::from(at) + f64::from(length);
                assert!(
                    f64::from(a.x.min(b.x)) <= x && x < end(a.x.max(b.x), 1920),
                    "{a:?} {b:?}"
                );
                assert!(
                    f64::from(a.y.min(b.y)) <= y && y < end(a.y.max(b.y), 1080),
                    "{a:?} {b:?}"
                );
            }
        }
        assert_eq!(Rect::new(3, 4, 0, 0).nearest_point(9.0, 9.0), (3.0, 4.0));
    }

    #[test]
    fn subtract_rect_handles_partial_and_full_occlusion() {
        let win = Rect::new(100, 100, 200, 150);
        let mut out = Vec::new();
        subtract_rect(win, Rect::new(0, 0, 1000, 1000), &mut out);
        assert!(out.is_empty(), "fully covered rect must leave nothing");

        subtract_rect(win, Rect::new(150, 100, 200, 150), &mut out);
        assert_eq!(out, vec![Rect::new(100, 100, 50, 150)]);
    }
}
