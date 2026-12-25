// SPDX-License-Identifier: MIT

use super::{Command, GAP, Menu, ROW_HEIGHT};
use crate::ui::{Edges, bar_strip};
use crowbar_theme::typography::TextSize;
use gpui::{Pixels, Size};

pub(super) const HEADING: f32 = 24.;
const TITLE_LINE: f32 = 17.;
const LIST: f32 = 360.;

#[derive(Clone, Copy)]
pub(super) struct Layout {
    pub split: usize,
    pub visible: usize,
    pub row: f32,
    pub compact: bool,
    pub padding: f32,
    pub edge: f32,
}

impl Layout {
    pub(super) fn fit(menu: &Menu, size: Size<Pixels>, edges: impl Into<Edges>) -> Self {
        let edges = edges.into();
        let text = edges.text;
        let width = f32::from(size.width);
        let space = f32::from(size.height) - bar_strip(edges, width) - edges.dock;
        let split = menu.actions_start();
        let actions = menu.rows.len() - split;
        let row = menu.row_height(split);
        let title = if menu.title.is_some() {
            12. + text.grow(TITLE_LINE)
        } else {
            0.
        };
        let group = if actions == 0 {
            0.
        } else {
            8. + actions as f32 * (text.grow(ROW_HEIGHT) + GAP) - GAP
        };
        let available = space - 12. - 14. - title - group;
        let visible = Self::rows(available, row, split, text);
        if width >= 360. && visible >= split.min(2) {
            return Self {
                split,
                visible,
                row,
                compact: false,
                padding: 6.,
                edge: 6.,
            };
        }
        let split = menu.rows.len();
        let (padding, edge, row) = if space < 80. { (2., 2., 24.) } else { (4., 4., 26.) };
        let title = if matches!(menu.rows[0].primary, Command::Open) {
            0.
        } else {
            text.grow(HEADING) + GAP
        };
        let available = space - 2. * (padding + 1. + edge) - title;
        let visible = Self::rows(available, row, split, text).max(1);
        Self {
            split,
            visible,
            row,
            compact: true,
            padding,
            edge,
        }
    }

    fn rows(space: f32, row: f32, count: usize, text: TextSize) -> usize {
        (((space + GAP).min(text.grow(LIST)) / (text.grow(row) + GAP)) as usize).min(count)
    }

    pub(super) fn last(self) -> usize {
        self.split - self.visible
    }

    pub(super) fn reveal(self, first: usize, focused: Option<usize>) -> usize {
        let first = first.min(self.last());
        if let Some(row) = focused.filter(|&i| i < self.split) {
            first.clamp((row + 1).saturating_sub(self.visible), row)
        } else {
            first
        }
    }
}
