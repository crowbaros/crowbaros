// SPDX-License-Identifier: MIT

use crate::ui::bar_strip;
use crowbar_theme::typography::TextSize;
use gpui::{Pixels, Size, px};

pub(super) struct Layout {
    pub compact: bool,
    pub icons: bool,
    pub top: f32,
    pub side: f32,
    pub pad: f32,
    pub inset: f32,
    pub action: f32,
    pub step: f32,
    pub slider: f32,
    pub line: f32,
    pub width: f32,
    pub bar: f32,
}

impl Layout {
    pub(super) fn fit(viewport: Size<Pixels>, text: TextSize) -> Self {
        let compact = viewport.width < px(text.grow(350.)) || viewport.height < px(text.grow(256.));
        let (top, side, pad, inset, action, line) = if compact {
            (4., 5., 3., 4., 26., 16.)
        } else {
            (8., 12., 6., 5., 32., 18.)
        };
        let action = text.grow(action);
        Self {
            compact,
            icons: compact && viewport.width < px(text.grow(296.)),
            top,
            side,
            pad,
            inset,
            action,
            step: action.min(text.grow(30.)),
            slider: action.min(text.grow(28.)),
            line: text.scale(line),
            width: text.grow(344.),
            bar: bar_strip(text, viewport.width.into()),
        }
    }
}
