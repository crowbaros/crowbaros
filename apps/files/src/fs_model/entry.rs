// SPDX-License-Identifier: MIT
//! Entry metadata, classification, display formatting, and sorting.

use chrono::{DateTime, Datelike, Local, Timelike};
use std::{
    cmp::Ordering,
    path::{Path, PathBuf},
    time::SystemTime,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum FileCategory {
    Folder,
    Image,
    Text,
    Code,
    Audio,
    Video,
    Archive,
    Pdf,
    Binary,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SortField {
    #[default]
    Name,
    Modified,
    Size,
    Kind,
}

impl SortField {
    pub(crate) const ALL: [Self; 4] = [Self::Name, Self::Modified, Self::Size, Self::Kind];

    pub(crate) fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Modified => "Modified",
            Self::Size => "Size",
            Self::Kind => "Type",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum SortOrder {
    #[default]
    Asc,
    Desc,
}

impl SortOrder {
    pub(crate) fn toggle(self) -> Self {
        match self {
            Self::Asc => Self::Desc,
            Self::Desc => Self::Asc,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub(crate) name: String,
    pub(crate) path: PathBuf,
    pub(crate) is_dir: bool,
    pub(crate) is_special: bool,
    pub(crate) is_symlink: bool,
    pub(crate) symlink_target: Option<PathBuf>,
    pub(crate) size: u64,
    pub(crate) child_count: Option<usize>,
    pub(crate) modified: Option<SystemTime>,
    pub(crate) mode: u32,
    /// Device and inode of the entry itself (without following a symlink), captured at listing time.
    pub(crate) identity: Option<(u64, u64)>,
    pub(crate) hidden: bool,
    pub(crate) category: FileCategory,
    pub(crate) kind_label: String,
    pub(crate) trash_original: Option<PathBuf>,
}

impl Entry {
    pub(crate) fn icon_name(&self) -> &'static str {
        if self.is_dir {
            return special_folder_icon(&self.name).unwrap_or("folder");
        }
        match self.category {
            FileCategory::Folder => "folder",
            FileCategory::Image => "file-image",
            FileCategory::Text | FileCategory::Pdf => "file-text",
            FileCategory::Code => "file-code",
            FileCategory::Audio => "file-audio",
            FileCategory::Video => "file-video",
            FileCategory::Archive => "file-archive",
            FileCategory::Binary => "file",
        }
    }

    pub(crate) fn is_previewable_image(&self) -> bool {
        if self.is_dir || self.category != FileCategory::Image {
            return false;
        }
        matches!(
            extension_lower(&self.path).as_deref(),
            Some("png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp")
        )
    }

    pub(crate) fn is_previewable_text(&self) -> bool {
        !self.is_dir && matches!(self.category, FileCategory::Text | FileCategory::Code)
    }

    pub(crate) fn subtitle(&self) -> String {
        if self.is_dir {
            format!("Folder · {}", format_item_count(self.child_count))
        } else {
            format!("{} · {}", self.kind_label, format_size(self.size))
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SidebarEntry {
    pub(crate) label: String,
    pub(crate) icon: &'static str,
    pub(crate) path: PathBuf,
}

pub(crate) fn special_folder_icon(name: &str) -> Option<&'static str> {
    match name {
        "Documents" => Some("documents"),
        "Downloads" => Some("downloads"),
        "Music" => Some("music"),
        "Pictures" => Some("pictures"),
        "Videos" => Some("videos"),
        _ => None,
    }
}

pub(super) fn extension_lower(path: &Path) -> Option<String> {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase)
}

pub(crate) fn classify(path: &Path, is_dir: bool) -> (FileCategory, String) {
    if is_dir {
        return (FileCategory::Folder, "Folder".into());
    }
    let ext = extension_lower(path);
    match ext.as_deref() {
        Some("png") => (FileCategory::Image, "PNG image".into()),
        Some("jpg" | "jpeg") => (FileCategory::Image, "JPEG image".into()),
        Some("webp") => (FileCategory::Image, "WebP image".into()),
        Some("gif") => (FileCategory::Image, "GIF image".into()),
        Some("bmp") => (FileCategory::Image, "BMP image".into()),
        Some("svg") => (FileCategory::Image, "SVG image".into()),
        Some("ico" | "avif" | "heic" | "jxl" | "tiff" | "tif") => (FileCategory::Image, "Image".into()),
        Some("pdf") => (FileCategory::Pdf, "PDF document".into()),
        Some("md" | "markdown") => (FileCategory::Text, "Markdown".into()),
        Some("txt") => (FileCategory::Text, "Plain text".into()),
        Some("log") => (FileCategory::Text, "Log file".into()),
        Some("patch" | "diff") => (FileCategory::Text, "Patch".into()),
        Some("csv" | "tsv") => (FileCategory::Text, "Table".into()),
        Some("ini" | "cfg" | "conf" | "env" | "desktop" | "list") => (FileCategory::Text, "Configuration".into()),
        Some("rs") => (FileCategory::Code, "Rust source".into()),
        Some("py") => (FileCategory::Code, "Python script".into()),
        Some("js" | "mjs" | "cjs") => (FileCategory::Code, "JavaScript".into()),
        Some("ts" | "tsx") => (FileCategory::Code, "TypeScript".into()),
        Some("jsx") => (FileCategory::Code, "JSX".into()),
        Some("c" | "h") => (FileCategory::Code, "C source".into()),
        Some("cc" | "cpp" | "cxx" | "hpp") => (FileCategory::Code, "C++ source".into()),
        Some("go") => (FileCategory::Code, "Go source".into()),
        Some("sh" | "bash" | "zsh" | "fish") => (FileCategory::Code, "Shell script".into()),
        Some("json") => (FileCategory::Code, "JSON".into()),
        Some("toml") => (FileCategory::Code, "TOML".into()),
        Some("yaml" | "yml") => (FileCategory::Code, "YAML".into()),
        Some("xml" | "html" | "htm") => (FileCategory::Code, "Markup".into()),
        Some("css" | "scss") => (FileCategory::Code, "Stylesheet".into()),
        Some("sql" | "lua" | "rb" | "java" | "kt" | "swift" | "zig" | "nix") => {
            (FileCategory::Code, "Source code".into())
        }
        Some("mp3" | "flac" | "wav" | "ogg" | "opus" | "m4a" | "aac") => (FileCategory::Audio, "Audio".into()),
        Some("mp4" | "mkv" | "webm" | "mov" | "avi" | "m4v") => (FileCategory::Video, "Video".into()),
        Some("zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "tgz") => {
            (FileCategory::Archive, "Archive".into())
        }
        _ => {
            let name = path.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            if matches!(
                name,
                "Makefile"
                    | "Dockerfile"
                    | "LICENSE"
                    | "README"
                    | "Cargo.lock"
                    | ".gitignore"
                    | ".bashrc"
                    | ".zshrc"
                    | ".profile"
            ) {
                (FileCategory::Text, "Plain text".into())
            } else {
                (FileCategory::Binary, "File".into())
            }
        }
    }
}

pub(crate) fn format_size(bytes: u64) -> String {
    const KB: f64 = 1_000.0;
    const MB: f64 = 1_000_000.0;
    const GB: f64 = 1_000_000_000.0;
    const TB: f64 = 1_000_000_000_000.0;

    let b = bytes as f64;
    if bytes < 1_000 {
        format!("{bytes} B")
    } else if b < MB {
        format!("{:.1} KB", b / KB)
    } else if b < GB {
        format!("{:.1} MB", b / MB)
    } else if b < TB {
        format!("{:.1} GB", b / GB)
    } else {
        format!("{:.1} TB", b / TB)
    }
}

pub(crate) fn format_item_count(count: Option<usize>) -> String {
    match count {
        None => "—".into(),
        Some(0) => "No items".into(),
        Some(1) => "1 item".into(),
        Some(n) => format!("{n} items"),
    }
}

pub(crate) fn format_short_date(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "—".into();
    };
    let dt: DateTime<Local> = time.into();
    format!("{}/{}/{:02}", dt.month(), dt.day(), dt.year().rem_euclid(100))
}

pub(crate) fn format_inspector_date(time: Option<SystemTime>) -> String {
    let Some(time) = time else {
        return "—".into();
    };
    let dt: DateTime<Local> = time.into();
    let (is_pm, hour12) = dt.hour12();
    let suffix = if is_pm { "PM" } else { "AM" };
    format!(
        "{}/{}/{:02} {}:{:02}{}",
        dt.month(),
        dt.day(),
        dt.year().rem_euclid(100),
        hour12,
        dt.minute(),
        suffix
    )
}

pub(crate) fn format_permissions(mode: u32) -> String {
    let bits = [
        (0o400, 'r'),
        (0o200, 'w'),
        (0o100, 'x'),
        (0o040, 'r'),
        (0o020, 'w'),
        (0o010, 'x'),
        (0o004, 'r'),
        (0o002, 'w'),
        (0o001, 'x'),
    ];
    bits.iter()
        .map(|(mask, ch)| if mode & mask != 0 { *ch } else { '-' })
        .collect()
}

pub(crate) fn sort_entries(entries: &mut [Entry], field: SortField, order: SortOrder) {
    entries.sort_by(|a, b| {
        match (a.is_dir, b.is_dir) {
            (true, false) => return Ordering::Less,
            (false, true) => return Ordering::Greater,
            _ => {}
        }
        let cmp = match field {
            SortField::Name => a.name.to_lowercase().cmp(&b.name.to_lowercase()),
            SortField::Modified => a.modified.cmp(&b.modified),
            SortField::Size => {
                if a.is_dir && b.is_dir {
                    a.child_count.cmp(&b.child_count)
                } else {
                    a.size.cmp(&b.size)
                }
            }
            SortField::Kind => a.kind_label.to_lowercase().cmp(&b.kind_label.to_lowercase()),
        };
        let ordered = match order {
            SortOrder::Asc => cmp,
            SortOrder::Desc => cmp.reverse(),
        };
        if ordered == Ordering::Equal {
            a.name.to_lowercase().cmp(&b.name.to_lowercase())
        } else {
            ordered
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_sizes_and_counts() {
        assert_eq!(format_size(63), "63 B");
        assert_eq!(format_size(11_800), "11.8 KB");
        assert_eq!(format_size(342_800), "342.8 KB");
        assert_eq!(format_size(3_000_000), "3.0 MB");
        assert_eq!(format_item_count(Some(0)), "No items");
        assert_eq!(format_item_count(Some(1)), "1 item");
        assert_eq!(format_item_count(Some(20)), "20 items");
        assert_eq!(format_permissions(0o755), "rwxr-xr-x");
        assert_eq!(format_permissions(0o644), "rw-r--r--");
    }
}
