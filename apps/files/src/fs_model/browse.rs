// SPDX-License-Identifier: MIT
//! Directory listing, sidebar home/drive discovery, recents, and recursive search.

use super::entry::{Entry, FileCategory, SidebarEntry, SortField, SortOrder, classify, sort_entries};
use std::{
    collections::VecDeque,
    fs::{self, Metadata},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicBool, Ordering},
};

fn shallow_child_count(dir: &Path, show_hidden: bool) -> Option<usize> {
    let rd = fs::read_dir(dir).ok()?;
    let mut count = 0usize;
    for item in rd.flatten() {
        let hidden = item.file_name().to_str().is_some_and(|s| s.starts_with('.'));
        if show_hidden || !hidden {
            count += 1;
        }
    }
    Some(count)
}

pub(super) fn build_entry(path: PathBuf, show_hidden_for_count: bool) -> Option<Entry> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let sym_meta = fs::symlink_metadata(&path).ok()?;
    let identity = Some((sym_meta.dev(), sym_meta.ino()));
    let is_symlink = sym_meta.file_type().is_symlink();
    let symlink_target = if is_symlink { fs::read_link(&path).ok() } else { None };
    let target_meta: Metadata = if is_symlink {
        fs::metadata(&path).unwrap_or(sym_meta)
    } else {
        sym_meta
    };
    let is_dir = target_meta.is_dir();
    let is_special = !is_dir && !target_meta.is_file();
    let hidden = name.starts_with('.');
    let child_count = if is_dir {
        shallow_child_count(&path, show_hidden_for_count)
    } else {
        None
    };
    // Pipes, sockets, and devices are never previewed or opened for reading.
    let (category, kind_label) = if is_special {
        (FileCategory::Binary, "Special file".into())
    } else {
        classify(&path, is_dir)
    };
    Some(Entry {
        name,
        path,
        is_dir,
        is_special,
        is_symlink,
        symlink_target,
        size: target_meta.len(),
        child_count,
        modified: target_meta.modified().ok(),
        mode: target_meta.permissions().mode(),
        identity,
        hidden,
        category,
        kind_label,
        trash_original: None,
    })
}

pub(crate) fn read_directory(
    dir: &Path,
    show_hidden: bool,
    sort_field: SortField,
    sort_order: SortOrder,
) -> Result<Vec<Entry>, String> {
    read_directory_cancellable(dir, show_hidden, sort_field, sort_order, &AtomicBool::new(false))
}

pub(crate) fn read_directory_cancellable(
    dir: &Path,
    show_hidden: bool,
    sort_field: SortField,
    sort_order: SortOrder,
    cancel: &AtomicBool,
) -> Result<Vec<Entry>, String> {
    read_directory_showing(dir, show_hidden, sort_field, sort_order, cancel, None)
}

pub(crate) fn read_directory_showing(
    dir: &Path,
    show_hidden: bool,
    sort_field: SortField,
    sort_order: SortOrder,
    cancel: &AtomicBool,
    reveal: Option<&Path>,
) -> Result<Vec<Entry>, String> {
    let rd = fs::read_dir(dir).map_err(|e| format!("Cannot open {}: {e}", dir.display()))?;
    let mut entries = Vec::new();
    for item in rd.flatten() {
        if cancel.load(Ordering::Relaxed) {
            return Ok(Vec::new());
        }
        let p = item.path();
        if let Some(entry) = build_entry(p, show_hidden)
            && (show_hidden || !entry.hidden || reveal == Some(&entry.path))
        {
            entries.push(entry);
        }
    }
    sort_entries(&mut entries, sort_field, sort_order);
    Ok(entries)
}

pub(crate) fn format_folder_preview(items: &[Entry]) -> String {
    if items.is_empty() {
        "Empty folder".to_string()
    } else {
        items
            .iter()
            .take(28)
            .map(|e| {
                if e.is_dir {
                    format!("{}/", e.name)
                } else {
                    format!("{}  ({})", e.name, crowbar_ui::file_size(e.size))
                }
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

pub(crate) fn home_folders(home: &Path) -> Vec<SidebarEntry> {
    let Ok(rd) = fs::read_dir(home) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    for item in rd.flatten() {
        let name = item.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        let path = item.path();
        if fs::metadata(&path).is_ok_and(|m| m.is_dir()) {
            dirs.push(SidebarEntry { label: name, path });
        }
    }
    dirs.sort_by_key(|a| a.label.to_lowercase());
    dirs
}

pub(crate) fn drives() -> Vec<SidebarEntry> {
    let mut out = vec![SidebarEntry {
        label: "System".into(),
        path: PathBuf::from("/"),
    }];
    let Ok(mounts) = fs::read_to_string("/proc/mounts") else {
        return out;
    };
    for line in mounts.lines() {
        let mut parts = line.split_whitespace();
        let Some(_dev) = parts.next() else { continue };
        let Some(target) = parts.next() else { continue };
        let decoded = target.replace("\\040", " ");
        if decoded.starts_with("/media/") || decoded.starts_with("/mnt/") || decoded.starts_with("/run/media/") {
            let p = PathBuf::from(&decoded);
            if p.is_dir() && !out.iter().any(|e| e.path == p) {
                let label = p.file_name().and_then(|n| n.to_str()).unwrap_or(&decoded).to_string();
                out.push(SidebarEntry { label, path: p });
            }
        }
    }
    out
}

pub(crate) fn read_recents_cancellable(home: &Path, max_items: usize, cancel: &AtomicBool) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut queue: VecDeque<(PathBuf, usize)> = VecDeque::new();
    queue.push_back((home.to_path_buf(), 0));
    let mut visited_dirs = 0usize;

    while let Some((dir, depth)) = queue.pop_front() {
        if visited_dirs >= 80 || cancel.load(Ordering::Relaxed) {
            break;
        }
        visited_dirs += 1;
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for item in rd.flatten() {
            if cancel.load(Ordering::Relaxed) {
                return Vec::new();
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                if depth < 2 {
                    queue.push_back((path, depth + 1));
                }
            } else if let Some(entry) = build_entry(path, false) {
                found.push(entry);
            }
        }
    }
    found.sort_by_key(|a| std::cmp::Reverse(a.modified));
    found.truncate(max_items);
    found
}

#[cfg(test)]
pub(crate) fn search_below(root: &Path, query: &str, show_hidden: bool, max_results: usize) -> Vec<Entry> {
    search_below_cancellable(root, query, show_hidden, max_results, &AtomicBool::new(false))
}

pub(crate) fn search_below_cancellable(
    root: &Path,
    query: &str,
    show_hidden: bool,
    max_results: usize,
    cancel: &AtomicBool,
) -> Vec<Entry> {
    let q = query.trim().to_lowercase();
    if q.is_empty() {
        return Vec::new();
    }
    let terms: Vec<&str> = q.split_whitespace().collect();
    let mut results = Vec::new();
    let mut queue = VecDeque::new();
    queue.push_back((root.to_path_buf(), 0usize));
    let mut visited_dirs = 0usize;

    while let Some((dir, depth)) = queue.pop_front() {
        if visited_dirs >= 1500 || results.len() >= max_results || cancel.load(Ordering::Relaxed) {
            break;
        }
        visited_dirs += 1;
        let Ok(rd) = fs::read_dir(&dir) else { continue };
        for item in rd.flatten() {
            if results.len() >= max_results || cancel.load(Ordering::Relaxed) {
                break;
            }
            let name = item.file_name().to_string_lossy().into_owned();
            if !show_hidden && name.starts_with('.') {
                continue;
            }
            let path = item.path();
            let lower = name.to_lowercase();
            if terms.iter().all(|t| lower.contains(t))
                && let Some(entry) = build_entry(path.clone(), show_hidden)
            {
                results.push(entry);
            }
            if depth < 6
                && let Ok(meta) = fs::symlink_metadata(&path)
                && meta.is_dir()
                && !meta.file_type().is_symlink()
            {
                queue.push_back((path, depth + 1));
            }
        }
    }
    if cancel.load(Ordering::Relaxed) {
        return Vec::new();
    }
    sort_entries(&mut results, SortField::Name, SortOrder::Asc);
    results
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fs_model::test_support::temp_dir;

    #[test]
    fn search_finds_nested_files() {
        let root = temp_dir("search");
        fs::create_dir_all(root.join("nested/deep")).unwrap();
        fs::write(root.join("nested/deep/stream-test2.png"), b"png").unwrap();
        fs::write(root.join("other.txt"), b"txt").unwrap();

        let hits = search_below(&root, "stream test2", false, 50);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "stream-test2.png");

        let cancelled = AtomicBool::new(true);
        assert!(search_below_cancellable(&root, "stream test2", false, 50, &cancelled).is_empty());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn format_folder_preview_handles_empty_and_entries() {
        assert_eq!(format_folder_preview(&[]), "Empty folder");

        let root = temp_dir("folder-preview");
        fs::create_dir(root.join("sub")).unwrap();
        fs::write(root.join("a.txt"), "hello").unwrap();
        let entries = read_directory(&root, false, SortField::Name, SortOrder::Asc).unwrap();
        assert_eq!(format_folder_preview(&entries), "sub/\na.txt  (5 B)");

        let _ = fs::remove_dir_all(&root);
    }
}
