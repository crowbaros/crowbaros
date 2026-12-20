// SPDX-License-Identifier: MIT

use super::{Account, person_file_with, save_in};
use crowbar_fs::{open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use crowbar_protocol::launcher::{LauncherUsage, MAX_REPLY_BYTES};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use std::{
    fs::File,
    io::{self, Read},
    os::unix::fs::MetadataExt,
    path::Path,
    time::SystemTime,
};

const STATE: &str = ".local/state/crowbaros";
const HISTORY: &str = "launcher.json";

pub(crate) fn read(person: &Account) -> Result<LauncherUsage, String> {
    load(person)?.ok_or_else(|| "Invalid launcher history".into())
}

fn load(person: &Account) -> Result<Option<LauncherUsage>, String> {
    let path = Path::new(STATE).join(HISTORY);
    let limit = MAX_REPLY_BYTES as u64;
    let Some(file) = person_file_with(person.uid, || open_regular_beneath_nofollow(&person.dir, &path, None))? else {
        return Ok(Some(LauncherUsage::default()));
    };
    if file.metadata().map_err(|e| e.to_string())?.len() >= limit {
        return Ok(None);
    }
    let mut data = Vec::new();
    file.take(limit).read_to_end(&mut data).map_err(|e| e.to_string())?;
    if data.len() >= MAX_REPLY_BYTES {
        return Ok(None);
    }
    Ok(serde_json::from_slice(&data).ok())
}

fn directory(person: &Account) -> io::Result<File> {
    let mut parent = open_dir_beneath_nofollow(&person.dir, Path::new(""))?;
    let flags = OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NOFOLLOW | OFlags::DIRECTORY;
    for part in Path::new(STATE) {
        match mkdirat(&parent, part, Mode::RWXU) {
            Ok(()) | Err(rustix::io::Errno::EXIST) => {}
            Err(error) => return Err(error.into()),
        }
        parent = openat(&parent, part, flags, Mode::empty())?.into();
        let metadata = parent.metadata()?;
        if metadata.uid() != person.uid || metadata.mode() & 0o022 != 0 {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
    }
    Ok(parent)
}

pub(crate) fn record(person: &Account, id: &str, query: Option<&str>) -> Result<(), String> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_err(|e| e.to_string())?;
    let mut usage = load(person)?.unwrap_or_default();
    usage.record(id, query, now.as_secs())?;
    let body = serde_json::to_vec(&usage).map_err(|e| e.to_string())?;
    let folder = directory(person).map_err(|e| e.to_string())?;
    save_in(&folder, HISTORY, &body)
}
