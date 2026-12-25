// SPDX-License-Identifier: MIT
//! Reads the person's own settings of a program with every file they include, so that what they
//! set wins wherever they wrote it.

use super::MAX_JSON_BYTES;
use crowbar_fs::ReadError;
use std::path::{Component, Path, PathBuf};

const MOST_FILES: usize = 64;

pub(super) fn texts(
    mut files: Vec<PathBuf>,
    ours: &[&Path],
    included: impl Fn(&Path, &str) -> Option<Vec<PathBuf>>,
) -> Option<Vec<String>> {
    let real: Vec<_> = ours.iter().filter_map(|path| path.canonicalize().ok()).collect();
    let is_ours = |path: &Path| ours.contains(&path) || path.canonicalize().is_ok_and(|path| real.contains(&path));
    let mut texts = Vec::new();
    let mut next = 0;
    while let Some(file) = files.get(next).cloned() {
        next += 1;
        if next > MOST_FILES {
            return None;
        }
        if is_ours(&file) {
            continue;
        }
        let bytes = match crowbar_fs::read_regular_bounded(&file, MAX_JSON_BYTES) {
            Ok(bytes) => bytes,
            Err(ReadError::NotFound(_)) => continue,
            Err(_) => return None,
        };
        let text = String::from_utf8_lossy(&bytes).into_owned();
        for path in included(&file, &text)? {
            if !files.contains(&path) {
                files.push(path);
            }
        }
        texts.push(text);
    }
    Some(texts)
}

pub(super) fn resolve(name: &str, file: &Path, xdg: &Path) -> Option<PathBuf> {
    match name.strip_prefix('~') {
        Some(rest) => {
            let home = xdg.parent().filter(|_| xdg.ends_with(".config"))?;
            Some(plain(&home.join(rest.strip_prefix('/')?)))
        }
        None => Some(plain(&file.parent()?.join(name))),
    }
}

fn plain(path: &Path) -> PathBuf {
    let mut plain = PathBuf::new();
    for part in path.components() {
        match part {
            Component::ParentDir => {
                plain.pop();
            }
            Component::CurDir => {}
            part => plain.push(part),
        }
    }
    plain
}
