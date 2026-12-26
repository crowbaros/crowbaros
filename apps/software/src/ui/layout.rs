// SPDX-License-Identifier: MIT

use crowbar_ui::{SIDEBAR_WIDTH, UiPalette};
use gpui::{Pixels, Window, px};

pub(super) const CONTENT_WIDTH: f32 = 896.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Layout {
    Sidebar,
    Compact,
}

impl Layout {
    const BESIDE_THE_SIDEBAR: f32 = 528.;
    const TALL: f32 = 440.;
    const TWO_COLUMNS: f32 = 860.;
    const COLUMN: f32 = 306.;
    const BETWEEN: f32 = 24.;

    pub(super) fn fit(p: UiPalette, window: &Window) -> Self {
        let there = window.viewport_size();
        if there.width >= p.grow(SIDEBAR_WIDTH) + px(Self::BESIDE_THE_SIDEBAR) && there.height >= px(Self::TALL) {
            Self::Sidebar
        } else {
            Self::Compact
        }
    }

    pub(super) fn is_short(p: UiPalette, window: &Window) -> bool {
        window.viewport_size().height < p.grow(Self::TALL)
    }

    pub(super) fn room(self, p: UiPalette, window: &Window) -> Pixels {
        let sidebar = match self {
            Self::Sidebar => p.grow(SIDEBAR_WIDTH),
            Self::Compact => px(0.),
        };
        let room = window.viewport_size().width - sidebar - px(2. * self.inset());
        room.min(px(CONTENT_WIDTH))
    }

    pub(super) fn columns(self, p: UiPalette, window: &Window) -> u16 {
        let whole = window.viewport_size().width;
        let room = self.room(p, window);
        if whole >= px(Self::TWO_COLUMNS) && room >= p.grow(Self::COLUMN) * 2. + px(Self::BETWEEN) {
            2
        } else {
            1
        }
    }

    pub(super) const fn inset(self) -> f32 {
        match self {
            Self::Sidebar => 24.,
            Self::Compact => 16.,
        }
    }
}
