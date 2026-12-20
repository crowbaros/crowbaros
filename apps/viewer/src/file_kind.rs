// SPDX-License-Identifier: MIT
use crate::image_document;
use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Photo,
    Video,
    Audio,
    Pdf,
    Other,
}

pub(crate) fn kind(path: &Path) -> Kind {
    if image_document::is_image_path(path) {
        return Kind::Photo;
    }
    match path
        .extension()
        .and_then(|s| s.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some(
            "mp4" | "mov" | "mkv" | "avi" | "webm" | "m4v" | "mpeg" | "mpg" | "ogv" | "3gp" | "mts" | "m2ts" | "ts"
            | "wmv",
        ) => Kind::Video,
        Some(
            "mp3" | "flac" | "wav" | "ogg" | "oga" | "opus" | "aac" | "m4a" | "aif" | "aiff" | "wma" | "mka" | "weba"
            | "spx",
        ) => Kind::Audio,
        Some("pdf") => Kind::Pdf,
        _ => Kind::Other,
    }
}
