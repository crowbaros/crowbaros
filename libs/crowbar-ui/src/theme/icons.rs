// SPDX-License-Identifier: MIT

use super::UiPalette;
use crate::{Icon, IconPalette};
use crowbar_theme::{
    color::selection_background,
    contrast_ratio, ensure_contrast,
    icons::{FolderColor, IconStyle},
};
use gpui::{Svg, prelude::*, px, rgb, svg};

impl UiPalette {
    pub fn with_icons(mut self, icons: IconStyle) -> Self {
        self.icons = IconPalette {
            treatment: icons.treatment,
            folder: self.folder_ink(icons.folder),
            packed: icons.apps.pack().is_some(),
        };
        self
    }

    pub fn icon(self, glyph: Icon, ink: u32, size: f32) -> Svg {
        svg()
            .data(glyph.svg(self.icons.treatment))
            .size(px(size))
            .text_color(rgb(ink))
    }

    pub fn folder_ink(self, choice: FolderColor) -> u32 {
        let pair = |light, dark| if self.is_dark { dark } else { light };
        let ink = match choice {
            FolderColor::Accent => self.accent,
            FolderColor::Blue => pair(0x215ebc, 0x75b5ff),
            FolderColor::Teal => pair(0x00705e, 0x53d4bc),
            FolderColor::Gold => pair(0x925900, 0xf5be60),
            FolderColor::Rose => pair(0xb83260, 0xff8baa),
            FolderColor::Violet => pair(0x7142bf, 0xc4a0ff),
            FolderColor::Neutral => self.text,
        };
        let surfaces = [self.canvas, self.surface, self.surface_elevated]
            .map(|bg| [bg, selection_background(bg, self.inks.selection)]);
        let surfaces = surfaces.as_flattened();
        let corrected = surfaces.iter().fold(ink, |fg, &bg| ensure_contrast(fg, bg, 3.25));
        if surfaces.iter().all(|&bg| contrast_ratio(corrected, bg) >= 3.) {
            corrected
        } else {
            self.text
        }
    }
}
