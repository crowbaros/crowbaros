// SPDX-License-Identifier: MIT

use crowbar_theme::typography::TextSize;

const SIDEBAR: f32 = 248.;
const EDITOR: f32 = 340.;
const EDITOR_MOST: f32 = 760.;
const PREVIEW: f32 = 284.;
const TWO_COLUMNS: f32 = 600.;
const LOW: f32 = 300.;
const LOWEST: f32 = 115.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Layout {
    pub(super) width: f32,
    pub(super) height: f32,
    pub(super) can_dock: bool,
    pub(super) docked: bool,
    pub(super) beside: bool,
    pub(super) sidebar: f32,
    pub(super) editor: f32,
    pub(super) preview: f32,
    text: TextSize,
}

impl Layout {
    pub(super) fn new(width: f32, height: f32, text: TextSize, wants_sidebar: bool) -> Self {
        let sidebar = text.grow(SIDEBAR).min(SIDEBAR * 1.35);
        let pair = text.grow(EDITOR) + PREVIEW;
        let can_dock = width >= sidebar + pair && height >= LOW;
        let docked = can_dock && wants_sidebar;
        let room = width - if docked { sidebar } else { 0. };
        let beside = room >= pair && height >= LOW;
        let editor = if beside {
            (room * 0.44)
                .clamp(text.grow(EDITOR), text.grow(EDITOR_MOST))
                .min(room - PREVIEW)
        } else {
            room
        };
        Self {
            width,
            height,
            can_dock,
            docked,
            beside,
            sidebar: sidebar.min(width),
            editor,
            preview: if beside { room - editor } else { room },
            text,
        }
    }

    pub(super) fn one_row(&self) -> bool {
        self.height < LOWEST
    }

    pub(super) fn low(&self) -> bool {
        self.height < LOW
    }

    pub(super) fn narrower_than(&self, designed: f32) -> bool {
        self.width < self.text.grow(designed)
    }

    pub(super) fn roomy(&self) -> bool {
        !self.narrower_than(860.)
    }

    pub(super) fn compact(&self) -> bool {
        self.narrower_than(520.)
    }

    pub(super) fn side(&self) -> f32 {
        if self.width < 480. { 12. } else { 24. }
    }

    pub(super) fn margin(&self) -> f32 {
        if self.editor < 340. { 12. } else { 20. }
    }

    pub(super) fn content(&self) -> f32 {
        (self.editor - 2. * self.margin()).clamp(1., self.text.grow(EDITOR_MOST) - 40.)
    }

    pub(super) fn columns(&self) -> usize {
        if self.content() >= self.text.grow(TWO_COLUMNS) {
            2
        } else {
            1
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Layout, PREVIEW, TextSize};

    #[test]
    fn every_window_gives_each_region_its_room_and_never_more_than_the_window_has() {
        for text in TextSize::STOPS {
            for wants_sidebar in [false, true] {
                for width in (213..=3840).step_by(7) {
                    for height in [133., 299., 300., 700., 2160.] {
                        let layout = Layout::new(width as f32, height, text, wants_sidebar);
                        let docked = if layout.docked { layout.sidebar } else { 0. };
                        let used = docked + layout.editor + if layout.beside { layout.preview } else { 0. };
                        assert!((used - layout.width).abs() < 0.01, "{layout:?}");
                        assert!(layout.content() > 0. && layout.content() <= layout.editor, "{layout:?}");
                        if layout.beside {
                            assert!(
                                layout.preview >= PREVIEW && layout.editor >= text.grow(super::EDITOR),
                                "{layout:?}"
                            );
                        }
                        assert!(!layout.docked || layout.beside && wants_sidebar, "{layout:?}");
                    }
                }
            }
        }
    }

    #[test]
    fn an_ordinary_window_shows_the_library_the_editor_and_the_preview_together() {
        for (width, docked, beside, columns) in [
            (560., false, false, 1),
            (700., false, true, 1),
            (1000., true, true, 1),
            (1920., true, true, 2),
            (3440., true, true, 2),
        ] {
            let layout = Layout::new(width, 700., TextSize::DEFAULT, true);
            assert_eq!(
                (layout.docked, layout.beside, layout.columns()),
                (docked, beside, columns),
                "{width}"
            );
        }
        assert!(!Layout::new(1000., 700., TextSize::DEFAULT, false).docked);
    }
}
