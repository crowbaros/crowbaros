// SPDX-License-Identifier: MIT

use super::{Head, MAX_JSON_BYTES, SavedAppearance, files, valid_id, wallpaper};
use rustix::fs::{AtFlags, unlinkat};
use std::{collections::BTreeSet, fs, io, path::Path};

const RETAINED: usize = 30;

fn reachable(dir: &Path, mut current: Head) -> io::Result<BTreeSet<String>> {
    let mut keep = BTreeSet::new();
    for _ in 0..RETAINED {
        let saved = current.load(dir)?;
        keep.insert(format!("revision-{}.json", current.record));
        if let Some(image) = saved.picture {
            keep.insert(format!("wallpaper-{}.rgba", image.id));
        }
        let Some(previous) = saved.previous else {
            break;
        };
        current.record = previous;
        current.revision -= 1;
    }
    Ok(keep)
}

fn is_object(dir: &Path, name: &str) -> bool {
    let path = dir.join(name);
    if let Some(id) = name
        .strip_prefix("revision-")
        .and_then(|name| name.strip_suffix(".json"))
    {
        return valid_id(id)
            && files::checked(&path, id, MAX_JSON_BYTES).is_ok_and(|bytes| {
                serde_json::from_slice::<SavedAppearance>(&bytes)
                    .is_ok_and(|saved| saved.schema_version == super::VERSION)
            });
    }
    if let Some(id) = name
        .strip_prefix("wallpaper-")
        .and_then(|name| name.strip_suffix(".rgba"))
    {
        return valid_id(id)
            && files::checked(&path, id, wallpaper::MAX_FILE_BYTES as u64)
                .is_ok_and(|bytes| wallpaper::decode(&bytes).is_ok());
    }
    false
}

pub(super) fn prune(dir: &Path, head: Head) -> io::Result<()> {
    let keep = reachable(dir, head)?;
    let handle = fs::File::open(dir)?;
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name();
        if let Some(name) = name.to_str()
            && !keep.contains(name)
            && entry.file_type()?.is_file()
            && is_object(dir, name)
        {
            unlinkat(&handle, name, AtFlags::empty())?;
        }
    }
    Ok(())
}
