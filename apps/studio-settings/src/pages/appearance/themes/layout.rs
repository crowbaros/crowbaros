// SPDX-License-Identifier: MIT

use super::content_width;
use crate::{layout::Layout, pages::appearance::tools::short_window};
use crowbar_theme::typography::TextSize;
use gpui::{Window, px};

pub(super) const MAX_COLUMNS: usize = 5;
pub(super) const MAX_ROWS: usize = 3;
pub(super) const PICTURES: usize = 3;

pub(super) struct HeaderLayout {
    pub(super) narrow: bool,
    pub(super) short: bool,
    pub(super) stack: bool,
    pub(super) width: f32,
    wallpaper_width: f32,
}

impl HeaderLayout {
    pub(super) fn new(window: &Window, text: TextSize) -> Self {
        let available = content_width(window, text);
        let narrow = available < 712.;
        let short = narrow && short_window(window) && available >= 568.;
        let stack = narrow && !short;
        let width = if available < 456. {
            ((available - 8.) * 0.4).clamp(1., 140.)
        } else if short {
            212.
        } else {
            (available * 0.44).clamp(160., 464.)
        };
        Self {
            narrow,
            short,
            stack,
            width,
            wallpaper_width: if stack { available } else { available - width - 16. },
        }
    }
}

pub(super) fn wallpaper_width(window: &Window, text: TextSize, editing: bool) -> f32 {
    if editing {
        content_width(window, text)
    } else {
        HeaderLayout::new(window, text).wallpaper_width
    }
}

pub(super) fn wallpapers_shown(width: f32) -> usize {
    if width < 248. {
        1
    } else if width < 324. {
        2
    } else {
        PICTURES
    }
}

pub(super) fn search_height(window: &Window, text: TextSize) -> f32 {
    text.grow(if Layout::short(window) { 34. } else { 38. })
}

pub(super) fn theme_grid(window: &Window, text: TextSize, expanded: bool, count: usize) -> (usize, usize) {
    let width = content_width(window, text);
    let height = window.viewport_size().height;
    let columns = if width < 336. {
        1
    } else if width < 460. {
        2
    } else if count <= 3 && !expanded && width <= 778. && height >= px(620.) {
        3
    } else if width >= 932. {
        MAX_COLUMNS
    } else if width >= 688. {
        4
    } else {
        3
    };
    let rows = if expanded {
        let header = HeaderLayout::new(window, text);
        let extra_row = if header.stack {
            960.
        } else {
            696. + header.width * 9. / 16.
        };
        1 + usize::from(height >= px(extra_row)) + usize::from(height >= px(extra_row + 176.))
    } else if height < px(640.) {
        1
    } else if height >= px(960.) {
        MAX_ROWS
    } else {
        2
    };
    (columns, columns * rows)
}
