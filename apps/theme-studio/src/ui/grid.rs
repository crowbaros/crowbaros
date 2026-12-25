// SPDX-License-Identifier: MIT

use super::layout::Layout;
use gpui::{Pixels, Size, px, size};
use std::ops::Range;

pub(super) const GAP: f32 = 16.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Grid {
    pub(super) across: usize,
    pub(super) side: f32,
    pub(super) width: f32,
    pub(super) picture: Size<Pixels>,
    pub(super) row: f32,
    pub(super) lead: usize,
    pub(super) inline: bool,
}

impl Grid {
    pub(super) fn fit(layout: Layout, least: f32, caption: f32) -> Self {
        let grid = Self::across(layout, least);
        let height = (grid.width * 9. / 16.).round();
        Self {
            picture: size(px(grid.width), px(height)),
            row: height + caption + GAP,
            ..grid
        }
    }

    pub(super) fn lines(layout: Layout, least: f32, height: f32, lead: usize) -> Self {
        let picture = height - 12.;
        Self {
            picture: size(px((picture * 16. / 9.).round()), px(picture)),
            row: height,
            lead,
            inline: true,
            ..Self::across(layout, least)
        }
    }

    fn across(layout: Layout, least: f32) -> Self {
        let side = layout.side();
        let room = (layout.width - 2. * side).max(1.);
        let across = (((room + GAP) / (least + GAP)) as usize).max(1);
        Self {
            across,
            side,
            width: (room - GAP * (across - 1) as f32) / across as f32,
            picture: Size::default(),
            row: 1.,
            lead: 0,
            inline: false,
        }
    }

    pub(super) fn rows(&self, count: usize) -> usize {
        self.lead + count.div_ceil(self.across)
    }

    pub(super) fn row_of(&self, place: usize) -> usize {
        self.lead + place / self.across
    }

    pub(super) fn places(&self, rows: Range<usize>, count: usize) -> Range<usize> {
        let first = |row: usize| (row.saturating_sub(self.lead) * self.across).min(count);
        first(rows.start)..first(rows.end)
    }

    pub(super) fn step(&self, from: usize, key: &str, count: usize, room: f32) -> Option<usize> {
        let last = count.checked_sub(1)?;
        let from = from.min(last);
        let page = ((room / self.row) as usize).max(1) * self.across;
        let up = |by: usize| {
            if from >= by { from - by } else { from % self.across }
        };
        let down = |by: usize| {
            if from + by <= last {
                from + by
            } else if from / self.across < last / self.across {
                last
            } else {
                from
            }
        };
        Some(match key {
            "left" => from.saturating_sub(1),
            "right" => (from + 1).min(last),
            "up" => up(self.across),
            "down" => down(self.across),
            "pageup" => up(page),
            "pagedown" => down(page),
            "home" => 0,
            "end" => last,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crowbar_theme::typography::TextSize;

    #[test]
    fn cards_fill_every_width_and_keys_stay_in_the_grid_and_their_column() {
        for width in (213..=3840).step_by(13) {
            let layout = Layout::new(width as f32, 700., TextSize::DEFAULT, true);
            for least in [176., 264.] {
                let grid = Grid::fit(layout, least, 40.);
                let used = grid.width * grid.across as f32 + GAP * (grid.across - 1) as f32 + 2. * grid.side;
                assert!((used - layout.width).abs() < 0.5);
                assert!(grid.across == 1 || grid.width >= least);
                for count in [1, 7, 60] {
                    assert!(grid.rows(count) * grid.across >= count);
                    let low = Grid::lines(layout, least, 48., 2);
                    for place in 0..count {
                        let row = low.row_of(place);
                        assert!(row >= 2 && row < low.rows(count) && low.places(row..row + 1, count).contains(&place));
                    }
                    assert!(low.places(0..2, count).is_empty());
                    for from in 0..count {
                        for key in ["left", "right", "up", "down", "pageup", "pagedown", "home", "end"] {
                            let next = grid.step(from, key, count, 600.).unwrap();
                            assert!(next < count);
                            let vertical = matches!(key, "up" | "down" | "pageup" | "pagedown");
                            let same = next % grid.across == from % grid.across;
                            assert!(!vertical || same || next == count - 1, "{key} from {from} of {count}");
                        }
                        assert_eq!(grid.step(from, "tab", count, 600.), None);
                    }
                }
                assert_eq!(grid.step(0, "down", 0, 600.), None);
            }
        }
    }
}
