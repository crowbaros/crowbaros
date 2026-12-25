// SPDX-License-Identifier: MIT

use crowbar_theme::typography::TextSize;
use std::ops::Range;

pub(in crate::pages) const FRAME: f32 = 6.;
pub(in crate::pages) const GAP: f32 = 4.;
const ROW_GAP: f32 = 10.;
pub(in crate::pages) const LABEL: f32 = 21.;
const LABEL_GAP: f32 = 4.;
const LEAST: f32 = 152.;
const GREATEST_LEAST: f32 = 264.;
const INLINE: f32 = 46.;
const INLINE_PADDING: f32 = 4.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::pages) struct Grid {
    pub(in crate::pages) count: usize,
    pub(in crate::pages) columns: usize,
    pub(in crate::pages) width: f32,
    pub(in crate::pages) height: f32,
    pub(in crate::pages) scene: f32,
    pub(in crate::pages) inline: bool,
}

impl Grid {
    pub(in crate::pages) fn fit(width: f32, inline: Option<f32>, label: f32, text: TextSize, count: usize) -> Self {
        let room = width + FRAME;
        let least = (width * 0.085 + 96.).clamp(LEAST, GREATEST_LEAST);
        let least = match inline {
            Some(_) => text.grow(LEAST).max(LEAST) + 60.,
            None => least.max(text.grow(120.)) + 2. * FRAME,
        };
        let columns = (((room + GAP) / (least + GAP)) as usize).max(1);
        let card = (room + GAP) / columns as f32 - GAP;
        let (height, scene) = match inline {
            Some(room) => {
                let height = text.grow(room.clamp(25., INLINE));
                (height, (height - 2. * INLINE_PADDING) * 16. / 9.)
            }
            None => {
                let scene = card - 2. * FRAME;
                let label = LABEL_GAP + text.grow(label);
                (scene * 9. / 16. + label + 2. * FRAME, scene)
            }
        };
        Self {
            count,
            columns,
            width: card,
            height,
            scene,
            inline: inline.is_some(),
        }
    }

    fn pitch(&self) -> f32 {
        self.height + if self.inline { GAP } else { ROW_GAP }
    }

    pub(in crate::pages) fn total_height(&self) -> f32 {
        let rows = self.count.div_ceil(self.columns);
        (rows as f32 * self.pitch() - (self.pitch() - self.height)).max(0.)
    }

    pub(in crate::pages) fn origin(&self, index: usize) -> (f32, f32) {
        let (row, column) = (index / self.columns, index % self.columns);
        (column as f32 * (self.width + GAP), row as f32 * self.pitch())
    }

    pub(in crate::pages) fn between(&self, top: f32, bottom: f32, spare_rows: usize) -> Range<usize> {
        let first = (top.max(0.) / self.pitch()) as usize;
        let last = (bottom.max(0.) / self.pitch()).ceil() as usize;
        let start = first.saturating_sub(spare_rows) * self.columns;
        let end = (last + spare_rows) * self.columns;
        start.min(self.count)..end.min(self.count)
    }

    pub(in crate::pages) fn step(&self, from: usize, key: &str, page: f32) -> Option<usize> {
        let last = self.count.checked_sub(1)?;
        let rows = ((page / self.pitch()) as usize).max(1) * self.columns;
        let down = |by: usize| {
            let next = from + by;
            if next <= last {
                next
            } else if from / self.columns < last / self.columns {
                last
            } else {
                from
            }
        };
        let up = |by: usize| {
            if from >= by { from - by } else { from % self.columns }
        };
        let next = match key {
            "left" => from.saturating_sub(1),
            "right" => (from + 1).min(last),
            "up" => up(self.columns),
            "down" => down(self.columns),
            "pageup" => up(rows),
            "pagedown" => down(rows),
            "home" => 0,
            "end" => last,
            _ => return None,
        };
        Some(next)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn grid() -> impl Strategy<Value = Grid> {
        let text = proptest::sample::select(TextSize::STOPS.to_vec());
        let inline = proptest::option::of(10_f32..80.);
        (120_f32..5200., inline, text, 0_usize..400)
            .prop_map(|(width, inline, text, count)| Grid::fit(width, inline, LABEL, text, count))
    }

    proptest! {
        #[test]
        fn cards_fill_the_width_and_never_overlap(width in 120_f32..5200., count in 1_usize..400) {
            let grid = Grid::fit(width, None, LABEL, TextSize::default(), count);
            let (x, _) = grid.origin(grid.columns - 1);
            prop_assert!((x + grid.width - (width + FRAME)).abs() < 0.5);
            prop_assert!(grid.columns == 1 || grid.scene >= LEAST - 0.5);
            prop_assert!(grid.scene <= 2. * GREATEST_LEAST);
            let (_, y) = grid.origin(count - 1);
            prop_assert!((y + grid.height - grid.total_height()).abs() < 0.5);
        }

        #[test]
        fn every_card_in_view_is_drawn(grid in grid(), top in -500_f32..60_000., height in 1_f32..3000.) {
            let drawn = grid.between(top, top + height, 0);
            for index in 0..grid.count {
                let (_, y) = grid.origin(index);
                if y < top + height && y + grid.height > top {
                    prop_assert!(drawn.contains(&index), "{index} at {y} of {drawn:?}");
                }
            }
            prop_assert!(drawn.len() <= ((height / grid.height) as usize + 3) * grid.columns);
        }

        #[test]
        fn arrows_stay_in_the_grid_and_in_their_column(grid in grid(), from in 0_usize..400, page in 0_f32..3000.) {
            prop_assume!(from < grid.count);
            for key in ["left", "right", "up", "down", "pageup", "pagedown", "home", "end"] {
                let next = grid.step(from, key, page).unwrap();
                prop_assert!(next < grid.count);
                if matches!(key, "up" | "down" | "pageup" | "pagedown") {
                    prop_assert!(next % grid.columns == from % grid.columns || next == grid.count - 1);
                }
            }
            prop_assert_eq!(grid.step(from, "tab", page), None);
        }
    }
}
