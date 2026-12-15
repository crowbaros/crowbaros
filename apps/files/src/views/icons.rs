// SPDX-License-Identifier: MIT

use crate::{
    fs_model::{Entry, FileCategory},
    state::ViewMode,
};
use crowbar_ui::{Icon, UiPalette};
use gpui::Svg;

pub(super) fn folder(name: &str) -> Icon {
    match name {
        "Documents" => Icon::Documents,
        "Downloads" => Icon::Downloads,
        "Music" => Icon::Music,
        "Pictures" => Icon::Pictures,
        "Videos" => Icon::Videos,
        _ => Icon::Folder,
    }
}

fn entry_icon(category: FileCategory, name: &str, p: UiPalette, ink: u32) -> (Icon, u32) {
    let icon = match category {
        FileCategory::Folder => return (folder(name), p.icons.folder),
        FileCategory::Image => Icon::Image,
        FileCategory::Text | FileCategory::Pdf => Icon::FileText,
        FileCategory::Code => Icon::FileCode,
        FileCategory::Audio => Icon::Audio,
        FileCategory::Video => Icon::Video,
        FileCategory::Archive => Icon::Archive,
        FileCategory::Binary => Icon::File,
    };
    (icon, ink)
}

impl Entry {
    pub(super) fn icon(&self, p: UiPalette, ink: u32, size: f32) -> Svg {
        let (symbol, color) = entry_icon(self.category, &self.name, p, ink);
        p.icon(symbol, color, size)
    }
}

impl ViewMode {
    pub(super) fn icon(self) -> Icon {
        match self {
            Self::Columns => Icon::Columns,
            Self::List => Icon::List,
            Self::Grid => Icon::Apps,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_view_distinguishes_folders_from_files_with_the_same_name() {
        let palette = UiPalette::default();
        for (name, expected) in [
            ("Documents", Icon::Documents),
            ("Downloads", Icon::Downloads),
            ("Music", Icon::Music),
            ("Pictures", Icon::Pictures),
            ("Videos", Icon::Videos),
            ("Work", Icon::Folder),
        ] {
            assert_eq!(folder(name), expected);
            for ink in [palette.text, palette.muted, palette.signal_fg()] {
                assert_eq!(
                    entry_icon(FileCategory::Folder, name, palette, ink),
                    (expected, palette.icons.folder)
                );
                assert_eq!(entry_icon(FileCategory::Binary, name, palette, ink), (Icon::File, ink));
            }
        }
    }
}
