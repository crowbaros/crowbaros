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
            "mp4" | "f4v" | "lrf" | "lrv" | "mov" | "qt" | "moov" | "qtvr" | "mkv" | "avi" | "divx" | "avf" | "webm"
            | "m4v" | "mpeg" | "mpg" | "mpe" | "vob" | "vdr" | "ogv" | "3gp" | "3gpp" | "mts" | "m2ts" | "m2t" | "ts"
            | "wmv",
        ) => Kind::Video,
        Some(
            "mp3" | "mp2" | "mpga" | "flac" | "wav" | "ogg" | "oga" | "opus" | "aac" | "adts" | "m4a" | "f4a" | "aif"
            | "aiff" | "wma" | "mka" | "weba" | "spx" | "3ga",
        ) => Kind::Audio,
        Some("pdf") => Kind::Pdf,
        _ => Kind::Other,
    }
}
