// SPDX-License-Identifier: MIT
//! Embedded SVG icons and small UI display helpers shared across Files views.

use gpui::{AssetSource, SharedString, Svg, prelude::*, px, rgb, svg};
use std::borrow::Cow;

pub(crate) struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(Some(Cow::Borrowed(match path {
            "folder" => include_bytes!("../assets/folder.svg"),
            "folder-open" => include_bytes!("../assets/folder-open.svg"),
            "file" => include_bytes!("../assets/file.svg"),
            "file-text" => include_bytes!("../assets/file-text.svg"),
            "file-code" => include_bytes!("../assets/file-code.svg"),
            "file-image" => include_bytes!("../assets/file-image.svg"),
            "file-audio" => include_bytes!("../assets/file-audio.svg"),
            "file-video" => include_bytes!("../assets/file-video.svg"),
            "file-archive" => include_bytes!("../assets/file-archive.svg"),
            "documents" => include_bytes!("../assets/documents.svg"),
            "downloads" => include_bytes!("../assets/downloads.svg"),
            "music" => include_bytes!("../assets/music.svg"),
            "pictures" => include_bytes!("../assets/pictures.svg"),
            "videos" => include_bytes!("../assets/videos.svg"),
            "home" => include_bytes!("../assets/home.svg"),
            "clock" => include_bytes!("../assets/clock.svg"),
            "trash" => include_bytes!("../assets/trash.svg"),
            "drive" => include_bytes!("../assets/drive.svg"),
            "pin" => include_bytes!("../assets/pin.svg"),
            "view-columns" => include_bytes!("../assets/view-columns.svg"),
            "view-list" => include_bytes!("../assets/view-list.svg"),
            "view-grid" => include_bytes!("../assets/view-grid.svg"),
            "sort" => include_bytes!("../assets/sort.svg"),
            "panel-right" => include_bytes!("../assets/panel-right.svg"),
            "split" => include_bytes!("../assets/split.svg"),
            "search" => include_bytes!("../assets/search.svg"),
            "chevron-right" => include_bytes!("../assets/chevron-right.svg"),
            "chevron-down" => include_bytes!("../assets/chevron-down.svg"),
            "open-external" => include_bytes!("../assets/open-external.svg"),
            "arrow-left" => include_bytes!("../assets/arrow-left.svg"),
            "arrow-right" => include_bytes!("../assets/arrow-right.svg"),
            "help" => include_bytes!("../assets/help.svg"),
            "close" => include_bytes!("../assets/close.svg"),
            "folder-plus" => include_bytes!("../assets/folder-plus.svg"),
            "symlink" => include_bytes!("../assets/symlink.svg"),
            _ => return Ok(None),
        })))
    }

    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

pub(crate) fn icon(name: &'static str, color: u32, size_px: f32) -> Svg {
    svg().path(name).size(px(size_px)).text_color(rgb(color))
}

pub(crate) fn elide_end(text: &str, max_chars: usize) -> String {
    let mut chars = text.chars();
    let prefix: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let mut trimmed: String = prefix.chars().take(max_chars.saturating_sub(1)).collect();
        trimmed.push('…');
        trimmed
    } else {
        prefix
    }
}
