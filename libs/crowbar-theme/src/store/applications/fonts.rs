// SPDX-License-Identifier: MIT

use super::{FileStatus, MAX_JSON_BYTES, personal, stage};
use crate::{
    fontconfig::{self, Generic},
    store::{
        ThemeStore,
        revisions::{Receipt, files},
    },
    typography::Typography,
};
use std::{
    io,
    path::{Path, PathBuf},
};

const FILE: &str = "60-crowbaros-fonts.conf";
const RECEIPT: &str = "fontconfig.sha256";
const SYSTEM_FOLDER: &str = "/etc/fonts";

fn own_rules(xdg: &Path, ours: &Path) -> Vec<Generic> {
    let folder = xdg.join("fontconfig");
    let texts = rule_files(&folder.join("conf.d")).and_then(|mut files| {
        files.push(folder.join("fonts.conf"));
        personal::texts(files, &[ours], |file, text| {
            let mut paths = Vec::new();
            for include in fontconfig::includes(text)? {
                let near = if include.in_config {
                    xdg.join(include.name.trim_start_matches('/'))
                } else {
                    personal::resolve(&include.name, file, xdg)?
                };
                if near.starts_with(SYSTEM_FOLDER) {
                    continue;
                }
                if near.is_dir() {
                    paths.extend(rule_files(&near)?);
                } else {
                    paths.push(near);
                }
            }
            Some(paths)
        })
    });
    texts.map_or_else(|| Generic::ALL.into(), |texts| fontconfig::spoken_of(&texts))
}

fn rule_files(folder: &Path) -> Option<Vec<PathBuf>> {
    let entries = match folder.read_dir() {
        Ok(entries) => entries,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Some(Vec::new()),
        Err(_) => return None,
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.ok()?.path();
        let name = path.file_name()?.as_encoded_bytes();
        if name.first().is_some_and(u8::is_ascii_digit) && name.ends_with(b".conf") {
            files.push(path);
        }
    }
    files.sort();
    Some(files)
}

pub(super) fn project(store: &ThemeStore, fonts: Typography) -> io::Result<FileStatus> {
    let conf = store.xdg_config_dir().join("fontconfig/conf.d");
    let path = conf.join(FILE);
    if path.is_symlink() || crowbar_fs::refuse_symlink_ancestors(&conf).is_err() {
        return Ok(FileStatus::Personal);
    }
    let previous = files::read(&path, MAX_JSON_BYTES)?;
    let receipts = store.appearance_directory();
    if previous.is_some()
        && Receipt::read(&receipts, RECEIPT, previous.as_deref())? != (Receipt::Written { these: true })
    {
        return Ok(FileStatus::Personal);
    }
    let text = fontconfig::render(fonts, &own_rules(store.xdg_config_dir(), &path));
    let bytes = text.as_bytes();
    if previous.as_deref() == Some(bytes) {
        return Ok(FileStatus::Unchanged);
    }
    let staged = stage(&path, bytes, None)?;
    match &previous {
        Some(existing) => {
            Receipt::write(&receipts, RECEIPT, &[existing, bytes])?;
            if files::read(&path, MAX_JSON_BYTES)?.as_ref() != Some(existing) {
                return Ok(FileStatus::Personal);
            }
            staged.persist(&path)?;
        }
        None => {
            Receipt::write(&receipts, RECEIPT, &[bytes])?;
            staged.persist_noclobber(&path)?;
        }
    }
    crowbar_fs::sync_parent_dir(&path)?;
    Receipt::write(&receipts, RECEIPT, &[bytes])?;
    Ok(FileStatus::Written)
}
