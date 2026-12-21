// SPDX-License-Identifier: MIT
//! Where displays sit on the desktop, in the logical pixels Fulcrum places
//! them by.

use super::{OutputDraft, OutputInfo};

/// The smallest scale Fulcrum takes, in 120ths.
pub const MIN_SCALE: i32 = 120;
/// The largest scale Fulcrum takes, in 120ths.
pub const MAX_SCALE: i32 = 360;
/// The step between scales, in 120ths.
pub const SCALE_STEP: i32 = 6;

/// A scale in 120ths as a percentage.
pub fn scale_percent(scale_120: i32) -> i64 {
    (i64::from(scale_120) * 100 + 60) / 120
}

/// The scale in 120ths `percent` names, or `None` for one Fulcrum refuses.
pub fn scale_from_percent(percent: i32) -> Option<i32> {
    let scale = percent.checked_mul(6)?;
    let whole = scale % 5 == 0 && (scale / 5) % SCALE_STEP == 0;
    (whole && (MIN_SCALE..=MAX_SCALE).contains(&(scale / 5))).then_some(scale / 5)
}

/// The desktop a display of `width` by `height` pixels covers at a scale.
pub fn logical_size(width: i32, height: i32, scale_120: i32) -> (i32, i32) {
    let scale = i64::from(if scale_120 > 0 { scale_120 } else { 120 });
    let logical = |pixels: i32| ((i64::from(pixels) * 120 + scale / 2) / scale).max(1) as i32;
    (logical(width), logical(height))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Area {
    x: i64,
    y: i64,
    width: i64,
    height: i64,
}

impl Area {
    fn of(draft: &OutputDraft) -> Self {
        let (width, height) = logical_size(draft.width, draft.height, draft.scale);
        Self {
            x: draft.x.into(),
            y: draft.y.into(),
            width: width.into(),
            height: height.into(),
        }
    }

    fn overlaps(self, other: Self) -> bool {
        self.x < other.x + other.width
            && other.x < self.x + self.width
            && self.y < other.y + other.height
            && other.y < self.y + self.height
    }

    fn seen_from(self, other: Self) -> Self {
        Self {
            x: self.x - other.x,
            y: self.y - other.y,
            ..self
        }
    }
}

/// The areas displays cover once Fulcrum has taken each draft in order. One
/// that changes width moves every display right of it along.
fn settled(live: &[OutputInfo], drafts: &[OutputDraft]) -> Vec<Area> {
    let mut areas: Vec<Area> = live
        .iter()
        .map(|output| Area::of(&OutputDraft::from_output(output)))
        .collect();
    for (index, (output, draft)) in live.iter().zip(drafts).enumerate() {
        let before = areas[index];
        let wanted = Area::of(draft);
        for (other, area) in areas.iter_mut().enumerate() {
            if other != index && area.x >= before.x + before.width {
                area.x += wanted.width - before.width;
            }
        }
        areas[index] = if draft.moves(output) {
            wanted
        } else {
            Area {
                x: before.x,
                y: before.y,
                ..wanted
            }
        };
    }
    areas
}

/// Refuses drafts that would put a display over another, naming both.
/// Displays that already overlap may move together.
pub(super) fn check_places(live: &[OutputInfo], drafts: &[OutputDraft]) -> Result<(), String> {
    let before = settled(live, &[]);
    let after = settled(live, drafts);
    for (index, (output, draft)) in live.iter().zip(drafts).enumerate() {
        if !draft.moves(output) {
            continue;
        }
        for (other, neighbor) in live.iter().enumerate() {
            let as_before = after[index].seen_from(after[other]) == before[index].seen_from(before[other])
                && (after[other].width, after[other].height) == (before[other].width, before[other].height);
            if other != index && !as_before && after[index].overlaps(after[other]) {
                return Err(format!(
                    "{} at {},{} would overlap {}.",
                    output.name, draft.x, draft.y, neighbor.name
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn output(index: usize, (width, height, x, y, scale): (i32, i32, i32, i32, i32)) -> OutputInfo {
        OutputInfo {
            name: format!("DP-{}", index + 1),
            identity: String::new(),
            width,
            height,
            refresh: 60_000,
            x,
            y,
            scale: scale * SCALE_STEP,
            modes: Vec::new(),
        }
    }

    fn screens() -> impl Strategy<Value = Vec<OutputInfo>> {
        let screen = (1..40_i32, 1..40_i32, -40..40_i32, -40..40_i32, 20..=60_i32);
        proptest::collection::vec(screen, 1..5)
            .prop_map(|screens| screens.into_iter().enumerate().map(|(i, s)| output(i, s)).collect())
    }

    fn cells(area: Area) -> impl Iterator<Item = (i64, i64)> {
        (area.x..area.x + area.width).flat_map(move |x| (area.y..area.y + area.height).map(move |y| (x, y)))
    }

    proptest! {
        #[test]
        fn a_place_is_taken_exactly_when_it_covers_no_part_of_another_display(
            live in screens(), x in -40..40_i32, y in -40..40_i32,
        ) {
            let mut drafts: Vec<_> = live.iter().map(OutputDraft::from_output).collect();
            prop_assume!((x, y) != (drafts[0].x, drafts[0].y));
            (drafts[0].x, drafts[0].y) = (x, y);
            let moved: std::collections::HashSet<_> = cells(Area::of(&drafts[0])).collect();
            let covered = drafts[1..].iter().any(|other| cells(Area::of(other)).any(|cell| moved.contains(&cell)));
            prop_assert_eq!(check_places(&live, &drafts).is_err(), covered);
        }

        #[test]
        fn displays_that_all_move_by_the_same_step_are_never_refused(
            live in screens(), dx in -40..40_i32, dy in -40..40_i32,
        ) {
            let drafts: Vec<_> = live
                .iter()
                .map(|output| {
                    let draft = OutputDraft::from_output(output);
                    OutputDraft { x: draft.x + dx, y: draft.y + dy, ..draft }
                })
                .collect();
            prop_assert_eq!(check_places(&live, &drafts), Ok(()));
        }

        #[test]
        fn a_scale_alone_is_never_refused_for_its_place(live in screens(), scale in 20..=60_i32) {
            let mut drafts: Vec<_> = live.iter().map(OutputDraft::from_output).collect();
            drafts[0].scale = scale * SCALE_STEP;
            prop_assert_eq!(check_places(&live, &drafts), Ok(()));
        }
    }

    #[test]
    fn a_percentage_names_a_scale_exactly_when_fulcrum_takes_it() {
        let named: Vec<_> = (-1000..=1000).filter_map(scale_from_percent).collect();
        let taken: Vec<_> = (MIN_SCALE..=MAX_SCALE).step_by(SCALE_STEP as usize).collect();
        assert_eq!(named, taken);
        for scale in taken {
            assert_eq!(scale_from_percent(scale_percent(scale) as i32), Some(scale));
        }
        assert_eq!(scale_from_percent(i32::MAX), None);
    }

    #[test]
    fn a_place_is_judged_after_a_new_scale_moves_the_displays_to_its_right() {
        let live = [output(0, (2560, 1440, 0, 0, 20)), output(1, (1920, 1080, 2560, 0, 20))];
        let mut drafts = live.each_ref().map(OutputDraft::from_output);
        drafts[0].scale = 240;
        drafts[0].x = 3200;
        assert_eq!(settled(&live, &drafts)[1].x, 1280);
        assert_eq!(check_places(&live, &drafts), Ok(()));
        drafts[0].x = 3199;
        assert_eq!(
            check_places(&live, &drafts),
            Err("DP-1 at 3199,0 would overlap DP-2.".into())
        );
    }

    #[test]
    fn places_at_the_edge_of_the_coordinate_range_are_judged_without_overflow() {
        let live = [
            output(0, (1920, 1080, 0, 0, 20)),
            output(1, (1920, 1080, i32::MAX, 0, 20)),
        ];
        let mut drafts = live.each_ref().map(OutputDraft::from_output);
        drafts[0].x = i32::MIN;
        assert_eq!(check_places(&live, &drafts), Ok(()));
        drafts[0].x = i32::MAX - 1;
        assert!(check_places(&live, &drafts).is_err());
    }
}
