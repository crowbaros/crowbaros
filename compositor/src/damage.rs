//! Damage: what changed on an output from one frame to the next, so that a
//! renderer draws only that.
//!
//! A frame's damage comes from its scene beside the last one drawn. A
//! surface that moved, appeared, or went damages where it was and where it
//! is; so does a frame that changed colour. A surface that only committed
//! damages what its commits damaged, as its client said, or all of it where
//! the commits do not say (see `surface/commit.rs`). Elements that changed places
//! in the order damage both places. An output that changed size or
//! background is damaged whole.
//!
//! A backend draws into a buffer that holds an older frame, as the frame
//! before last for two buffers that take turns. What it must draw is the
//! damage of every frame since: the tracker keeps the last few frames'
//! damage, and a buffer older than those is drawn whole.

use std::collections::HashMap;

use crate::{
    State,
    geometry::Rect,
    image::Image,
    model::{
        damage::{DamageTracker, Drawn},
        scene::{Element, OutputView, Scene},
        surface::Damage,
    },
};

/// How many frames' damage is kept.
const HISTORY: usize = 4;
/// Damage of more rectangles than this is drawn as one, around them all.
const MAX_RECTS: usize = 16;

impl DamageTracker {
    /// Whether a scene differs from the last one drawn, so that it must be
    /// drawn at all. Nothing is recorded.
    pub(crate) fn changes(&self, state: &State, scene: &Scene) -> bool {
        let Some((size, background, last)) = &self.last else {
            return true;
        };
        *size != scene.size
            || *background != scene.background
            || last.len() != on_output(scene).count()
            || last.iter().zip(on_output(scene)).any(|((before, commits), element)| {
                if before != element {
                    return true;
                }
                let Element::Surface { surface, .. } = element else {
                    return *commits != commits_of(state, element);
                };
                state
                    .surface(*surface)
                    .map_or(*commits != 0, |surface| surface.has_damage_since(*commits))
            })
    }

    /// The picture `draw` makes of a scene, for a backend that draws all of
    /// it: none where the last one drawn still holds, unless one is `due`
    /// all the same.
    pub(crate) fn picture(
        &mut self,
        state: &State,
        scene: &Scene,
        due: bool,
        draw: impl FnOnce(&Scene) -> Option<Image>,
    ) -> Option<Image> {
        if !due && !self.changes(state, scene) {
            return None;
        }
        let image = draw(scene)?;
        self.damage(state, scene, 1);
        Some(image)
    }

    /// What to draw of `scene` into a buffer that holds the frame drawn
    /// `age` frames ago: 1 for the last frame, and 0 for a buffer that holds
    /// none of them. The scene is recorded as drawn.
    pub(crate) fn damage(&mut self, state: &State, scene: &Scene, age: usize) -> Vec<Rect> {
        let drawn: Vec<Drawn> = on_output(scene)
            .map(|element| (*element, commits_of(state, element)))
            .collect();
        let whole = Rect::new(0, 0, scene.size.0, scene.size.1);
        let frame = match &self.last {
            Some((size, background, last)) if *size == scene.size && *background == scene.background => {
                match scene.output {
                    Some(OutputView::Mirror(_)) => changed(last, &drawn, &|_, _| None),
                    _ => changed(last, &drawn, &since(state)),
                }
            }
            _ => vec![whole],
        };
        self.history.push_front(frame);
        self.history.truncate(HISTORY);
        self.last = Some((scene.size, scene.background, drawn));
        if age == 0 || age > self.history.len() {
            return vec![whole];
        }
        simplify(self.history.iter().take(age).flatten().copied().collect(), whole)
    }
}

/// The elements that show on the scene's output. The rest are of windows on
/// another output, whose changes are nothing to this one.
fn on_output(scene: &Scene) -> impl Iterator<Item = &Element> {
    let whole = Rect::new(0, 0, scene.size.0, scene.size.1);
    scene
        .elements
        .iter()
        .filter(move |element| element.visible_rect().overlaps(&whole))
}

/// How many commits a surface has had applied: any of them may change what
/// it shows.
fn commits_of(state: &State, element: &Element) -> u64 {
    match element {
        Element::Surface { surface, .. } => state.surface(*surface).map_or(0, |surface| surface.commits),
        Element::Cursor { .. } => state.cursor_serial(),
        Element::Solid { .. }
        | Element::Frame { .. }
        | Element::Icon { .. }
        | Element::Glyph { .. }
        | Element::Scrim { .. }
        | Element::Ask { .. } => 0,
    }
}

/// What a surface's commits damaged, in its own coordinates, with its size
/// in them: None for all of it.
type Damaged = Option<(Vec<Rect>, (i32, i32))>;

/// A surface's damage since a count of its commits.
type Since<'a> = &'a dyn Fn(crate::model::ids::SurfaceId, u64) -> Damaged;

/// A surface's damage since a count of its commits, from the state.
fn since(state: &State) -> impl Fn(crate::model::ids::SurfaceId, u64) -> Damaged + '_ {
    |surface, commits| {
        let surface = state.surface(surface)?;
        let size = surface.current.size();
        let mut damage = Vec::new();
        for entry in surface.damage_since(commits)? {
            match entry {
                Damage::Whole => return None,
                Damage::Surface(rects) => damage.extend_from_slice(rects),
                Damage::Buffer(rects) => {
                    let buffer = surface.current.content.as_ref()?.size();
                    let destination = Rect::new(0, 0, size.0, size.1);
                    damage.extend(rects.iter().map(|r| {
                        let filtered =
                            Rect::new(r.x - 1, r.y - 1, r.width.saturating_add(2), r.height.saturating_add(2));
                        onto(&filtered, buffer, &destination)
                    }));
                }
            }
        }
        Some((damage, size))
    }
}

/// A rectangle of a surface, `size` in its own units, where the surface is
/// drawn into `rect`: scaled to it, rounded out, and cut to it.
fn onto(damaged: &Rect, size: (i32, i32), rect: &Rect) -> Rect {
    if size.0 <= 0 || size.1 <= 0 {
        return *rect;
    }
    // Clip client damage before scaling because clients often send i32::MAX which would overflow later sums.
    let damaged = damaged.intersection(&Rect::new(0, 0, size.0, size.1));
    if damaged.is_empty() {
        return Rect::default();
    }
    let (sx, sy) = (i64::from(rect.width), i64::from(rect.height));
    let (w, h) = (i64::from(size.0), i64::from(size.1));
    let down = |value: i64, scale: i64, of: i64| (value * scale).div_euclid(of);
    let up = |value: i64, scale: i64, of: i64| (value * scale + of - 1).div_euclid(of);
    let left = rect.x + down(i64::from(damaged.x), sx, w) as i32;
    let top = rect.y + down(i64::from(damaged.y), sy, h) as i32;
    let right = rect.x + up(i64::from(damaged.x) + i64::from(damaged.width), sx, w) as i32;
    let bottom = rect.y + up(i64::from(damaged.y) + i64::from(damaged.height), sy, h) as i32;
    Rect::new(left, top, right - left, bottom - top).intersection(rect)
}

/// Where two frames' elements differ.
fn changed(mut old: &[Drawn], mut new: &[Drawn], since: Since<'_>) -> Vec<Rect> {
    let mut damage = Vec::new();
    while let ([before, old_rest @ ..], [after, new_rest @ ..]) = (old, new)
        && before.0 == after.0
    {
        record_commit(&mut damage, after, before.1, since);
        (old, new) = (old_rest, new_rest);
    }
    while let ([old_rest @ .., before], [new_rest @ .., after]) = (old, new)
        && before.0 == after.0
    {
        record_commit(&mut damage, after, before.1, since);
        (old, new) = (old_rest, new_rest);
    }
    if old.is_empty() || new.is_empty() {
        damage.extend(old.iter().chain(new).map(|(element, _)| element.visible_rect()));
        return damage;
    }
    let mut previous = HashMap::with_capacity(old.len());
    for (element, commits) in old {
        let (_, copies) = previous.entry(element).or_insert((*commits, 0usize));
        *copies += 1;
    }
    let mut kept = Vec::with_capacity(old.len().min(new.len()));
    for drawn in new {
        if let Some((commits, copies)) = previous.get_mut(&drawn.0)
            && *copies > 0
        {
            *copies -= 1;
            kept.push(&drawn.0);
            record_commit(&mut damage, drawn, *commits, since);
        } else {
            damage.push(drawn.0.visible_rect());
        }
    }
    let mut kept = kept.into_iter();
    for (before, _) in old {
        if let Some((_, copies)) = previous.get_mut(before)
            && *copies > 0
        {
            *copies -= 1;
            damage.push(before.visible_rect());
        } else if let Some(after) = kept.next()
            && before != after
        {
            damage.push(before.visible_rect());
            damage.push(after.visible_rect());
        }
    }
    damage
}

fn record_commit(damage: &mut Vec<Rect>, (element, commits): &Drawn, before: u64, since: Since<'_>) {
    if *commits == before {
        return;
    }
    let visible = element.visible_rect();
    if let Element::Surface { surface, rect, .. } = element
        && let Some((rects, size)) = since(*surface, before)
    {
        damage.extend(
            rects
                .iter()
                .map(|damaged| onto(damaged, size, rect).intersection(&visible)),
        );
    } else {
        damage.push(visible);
    }
}

/// Rectangles inside the output, with none overlapping another: those that
/// overlap become the one around both. Too many become one.
pub(crate) fn simplify(rects: Vec<Rect>, output: Rect) -> Vec<Rect> {
    let mut out: Vec<Rect> = Vec::new();
    for rect in rects.iter().map(|rect| rect.intersection(&output)) {
        if rect.is_empty() {
            continue;
        }
        let mut merged = rect;
        // Merging may make it overlap one it did not before.
        while let Some(index) = out.iter().position(|other| other.overlaps(&merged)) {
            merged = merged.union(&out.swap_remove(index));
        }
        out.push(merged);
    }
    if out.len() > MAX_RECTS {
        let around = out.iter().fold(Rect::default(), |around, rect| around.union(rect));
        return vec![around];
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn surface(id: u64, rect: Rect, commits: u64) -> Drawn {
        (
            Element::Surface {
                surface: id,
                rect,
                clip: None,
            },
            commits,
        )
    }

    fn solid(rect: Rect, colour: u32) -> Drawn {
        (Element::Solid { rect, colour }, 0)
    }

    const OUTPUT: Rect = Rect::new(0, 0, 1000, 1000);

    /// Commits that do not say what they damaged.
    fn whole_surfaces(_: u64, _: u64) -> Damaged {
        None
    }

    #[test]
    fn a_whole_picture_is_drawn_when_due_or_changed_and_again_after_it_failed() {
        let state = State::new().unwrap();
        let mut tracker = DamageTracker::default();
        let scene = |background| Scene {
            output: None,
            size: (4, 4),
            background,
            elements: Vec::new(),
        };
        let mut drawn = |background, due, works: bool| {
            let picture = tracker.picture(&state, &scene(background), due, |_| works.then(|| Image::new(4, 4)));
            picture.is_some()
        };
        assert!(!drawn(1, false, false), "the first draw fails");
        assert!(drawn(1, false, true), "and is made again");
        assert!(!drawn(1, false, true), "nothing changed");
        assert!(drawn(1, true, true), "nothing changed, but one is due");
        assert!(!drawn(2, false, false), "a change fails to draw");
        assert!(drawn(2, false, true), "and is made again");
        assert!(!drawn(2, false, true), "nothing changed since");
    }

    #[test]
    fn a_tile_limits_whole_surface_and_partial_damage() {
        let tile = Rect::new(20, 20, 150, 150);
        let element = Element::Surface {
            surface: 1,
            rect: Rect::new(20, 20, 200, 200),
            clip: Some(tile),
        };
        let old = [(element, 1)];
        let new = [(element, 2)];
        assert_eq!(simplify(changed(&old, &new, &whole_surfaces), OUTPUT), [tile]);
        let since = |_: u64, _: u64| Some((vec![Rect::new(140, 10, 40, 20)], (200, 200)));
        assert_eq!(
            simplify(changed(&old, &new, &since), OUTPUT),
            [Rect::new(160, 30, 10, 20)]
        );
    }

    #[test]
    fn damage_far_past_the_surfaces_edge_is_cut_to_the_surface() {
        for (size, a) in [
            ((200, 100), Rect::new(100, 100, 200, 100)),
            ((200, 100), Rect::new(100, 100, 300, 150)),
        ] {
            for damaged in [
                Rect::new(0, 0, i32::MAX, i32::MAX),
                Rect::new(-5, -5, i32::MAX, i32::MAX),
                Rect::new(i32::MIN + 300, i32::MIN + 300, i32::MAX, i32::MAX),
            ] {
                let since = move |_: u64, _: u64| Some((vec![damaged], size));
                let damage = changed(&[surface(1, a, 4)], &[surface(1, a, 5)], &since);
                assert_eq!(simplify(damage, OUTPUT), [a], "{damaged:?} at {a:?}: all of the window");
            }
            let since = move |_: u64, _: u64| Some((vec![Rect::new(i32::MAX, i32::MAX, i32::MAX, i32::MAX)], size));
            let damage = changed(&[surface(1, a, 4)], &[surface(1, a, 5)], &since);
            assert_eq!(simplify(damage, OUTPUT), [], "past the corner");
        }
    }

    #[test]
    fn a_commit_that_says_what_it_damaged_damages_that_alone() {
        let a = Rect::new(100, 100, 200, 100);
        let since = |surface: u64, commits: u64| {
            assert_eq!((surface, commits), (1, 4));
            Some((vec![Rect::new(10, 20, 5, 5), Rect::new(190, 90, 50, 50)], (200, 100)))
        };
        let damage = changed(&[surface(1, a, 4)], &[surface(1, a, 6)], &since);
        assert_eq!(
            simplify(damage, OUTPUT),
            [Rect::new(110, 120, 5, 5), Rect::new(290, 190, 10, 10)],
            "inside the window, and cut to it"
        );
    }

    #[test]
    fn damage_on_a_scaled_output_covers_the_pixels_it_falls_on() {
        let rect = Rect::new(30, 30, 300, 150);
        let since = |_: u64, _: u64| Some((vec![Rect::new(1, 1, 1, 1)], (200, 100)));
        let damage = changed(&[surface(1, rect, 1)], &[surface(1, rect, 2)], &since);
        assert_eq!(simplify(damage, OUTPUT), [Rect::new(31, 31, 2, 2)]);
    }

    #[test]
    fn a_window_that_commits_as_it_is_raised_damages_where_it_overlaps() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 50, 100, 100);
        let nothing = |_: u64, _: u64| Some((Vec::new(), (100, 100)));
        let old = [surface(1, a, 1), surface(2, b, 1)];
        let new = [surface(2, b, 1), surface(1, a, 2)];
        assert_eq!(simplify(changed(&old, &new, &nothing), OUTPUT), [a.union(&b)]);
    }

    #[test]
    fn nothing_changed_is_no_damage() {
        let frame = [
            surface(1, Rect::new(0, 0, 10, 10), 3),
            solid(Rect::new(20, 20, 5, 5), 7),
        ];
        assert!(changed(&frame, &frame, &whole_surfaces).is_empty());
    }

    #[test]
    fn a_commit_damages_where_the_surface_is() {
        let a = Rect::new(10, 10, 100, 50);
        let b = Rect::new(300, 300, 100, 50);
        let old = [surface(1, a, 1), surface(2, b, 1)];
        let new = [surface(1, a, 1), surface(2, b, 2)];
        assert_eq!(simplify(changed(&old, &new, &whole_surfaces), OUTPUT), [b]);
    }

    #[test]
    fn a_move_damages_where_it_was_and_where_it_is() {
        let from = Rect::new(10, 10, 100, 50);
        let to = Rect::new(500, 10, 100, 50);
        let damage = simplify(
            changed(&[surface(1, from, 1)], &[surface(1, to, 1)], &whole_surfaces),
            OUTPUT,
        );
        assert_eq!(damage.len(), 2);
        assert!(damage.contains(&from) && damage.contains(&to));
    }

    #[test]
    fn a_frame_that_changes_colour_is_damaged() {
        let rect = Rect::new(8, 8, 2, 100);
        let damage = changed(&[solid(rect, 1)], &[solid(rect, 2)], &whole_surfaces);
        assert_eq!(simplify(damage, OUTPUT), [rect]);
    }

    #[test]
    fn adding_or_removing_another_copy_above_a_different_colour_damages_the_rect() {
        let rect = Rect::new(20, 10, 40, 40);
        let red = solid(rect, 0xffff_0000);
        let blue = solid(rect, 0xff00_00ff);
        let blue_on_top = [red, blue];
        let red_on_top = [red, blue, red];
        assert_eq!(
            simplify(changed(&blue_on_top, &red_on_top, &whole_surfaces), OUTPUT),
            [rect]
        );
        assert_eq!(
            simplify(changed(&red_on_top, &blue_on_top, &whole_surfaces), OUTPUT),
            [rect]
        );
    }

    #[test]
    fn an_extra_copy_between_other_changes_is_counted_in_both_directions() {
        let rect = Rect::new(20, 10, 40, 40);
        let a = solid(rect, 1);
        let b = solid(rect, 2);
        let left = solid(Rect::new(0, 0, 5, 5), 3);
        let right = solid(Rect::new(90, 0, 5, 5), 4);
        let old = [left, a, b];
        let new = [a, b, a, right];
        for (from, to) in [(&old[..], &new[..]), (&new[..], &old[..])] {
            let damage = simplify(changed(from, to, &whole_surfaces), OUTPUT);
            assert!(damage.contains(&rect));
            assert!(damage.contains(&left.0.visible_rect()));
            assert!(damage.contains(&right.0.visible_rect()));
        }
    }

    #[test]
    fn matching_elements_between_changes_keep_their_partial_damage_and_order() {
        let left = Rect::new(0, 0, 10, 10);
        let middle = Rect::new(50, 40, 100, 100);
        let right = Rect::new(200, 0, 10, 10);
        let still = solid(Rect::new(300, 0, 10, 10), 1);
        let old = [solid(left, 1), surface(1, middle, 3), still, solid(right, 1)];
        let new = [solid(left, 2), surface(1, middle, 5), still, solid(right, 2)];
        let since = |surface, commits| {
            assert_eq!((surface, commits), (1, 3));
            Some((vec![Rect::new(5, 5, 4, 7)], (100, 100)))
        };
        let damage = simplify(changed(&old, &new, &since), OUTPUT);
        assert_eq!(damage.len(), 3);
        assert!(damage.contains(&left) && damage.contains(&right));
        assert!(damage.contains(&Rect::new(55, 45, 4, 7)));
    }

    #[test]
    fn a_raised_window_damages_what_changed_places() {
        let a = Rect::new(0, 0, 100, 100);
        let b = Rect::new(50, 50, 100, 100);
        let old = [surface(1, a, 1), surface(2, b, 1)];
        let new = [surface(2, b, 1), surface(1, a, 1)];
        assert_eq!(simplify(changed(&old, &new, &whole_surfaces), OUTPUT), [a.union(&b)]);
    }

    #[test]
    fn damage_stays_inside_the_output_and_overlaps_merge() {
        let damage = simplify(
            vec![
                Rect::new(-10, -10, 20, 20),
                Rect::new(5, 5, 10, 10),
                Rect::new(990, 990, 50, 50),
            ],
            OUTPUT,
        );
        assert_eq!(damage, [Rect::new(0, 0, 15, 15), Rect::new(990, 990, 10, 10)]);
    }

    #[test]
    fn many_rectangles_become_one() {
        let rects = (0..40).map(|index| Rect::new(index * 20, 0, 10, 10)).collect();
        assert_eq!(simplify(rects, OUTPUT), [Rect::new(0, 0, 790, 10)]);
    }
}
