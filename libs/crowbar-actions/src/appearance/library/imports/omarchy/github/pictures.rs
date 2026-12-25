// SPDX-License-Identifier: MIT

use super::{
    super::super::{MAX_ART, PICTURE_LIMIT, Picture, Progress, Skips, Watch, raster},
    ActionError, Entry, Line, RAW,
    fetch::{self, Lost},
    raw, segment,
};
use crate::appearance::{
    AppearancePaths,
    library::left::{RemotePicture, RemotePictures, is_picture_name},
};
use crowbar_theme::images;
use std::{
    collections::BTreeMap,
    io::Write as _,
    path::{Path, PathBuf},
};

const LOST: Lost<'_> = Lost {
    missing: "These wallpapers are no longer on GitHub.",
    moved: "These wallpapers have moved on GitHub. Import the theme again from its new address.",
};

pub(super) fn choose(
    project: &str,
    commit: &str,
    entries: &BTreeMap<PathBuf, Entry>,
    skips: &mut Skips,
) -> RemotePictures {
    let mut files = Vec::new();
    let mut room = MAX_ART;
    for (path, entry) in entries {
        if raster(path).is_none() {
            skips.entry(path);
            continue;
        }
        let size = entry.size.unwrap_or_default();
        let name = path.to_str().filter(|name| is_picture_name(name));
        match name {
            _ if entry.is_link() => skips.linked += 1,
            _ if !entry.is_file() => skips.other += 1,
            _ if files.len() == PICTURE_LIMIT => skips.capped += 1,
            Some(name) if size > 0 && size <= images::MAX_FILE.min(room) => {
                room -= size;
                files.push(RemotePicture {
                    name: name.to_owned(),
                    size,
                    executable: entry.mode == "100755",
                    blob: entry.sha.clone(),
                });
            }
            Some(_) if size > 0 => skips.large += 1,
            _ => skips.unread += 1,
        }
    }
    RemotePictures {
        project: project.to_owned(),
        commit: commit.to_owned(),
        files,
    }
}

impl RemotePictures {
    /// Read them all. The second number counts those that are no pictures or are damaged. This
    /// blocks, so call it on a worker.
    pub fn read(&self, paths: &AppearancePaths, watch: Watch<'_>) -> Result<(Vec<Picture>, usize), ActionError> {
        let market = paths.marketplace();
        let line = Line {
            watch,
            fetch: &|url, accept, limit, seen| fetch::get(&market, url, accept, limit, &LOST, &watch, seen),
        };
        let mut skips = Skips::default();
        let pictures = read(self, &line, &mut skips)?;
        Ok((pictures, skips.unread + skips.mismatched))
    }
}

pub(super) fn read(remote: &RemotePictures, line: &Line<'_>, skips: &mut Skips) -> Result<Vec<Picture>, ActionError> {
    let total = remote.left().bytes;
    let raw = raw(&remote.project, &remote.commit);
    let mut done = 0;
    let read = std::thread::scope(|scope| {
        let mut readers = Vec::new();
        for file in &remote.files {
            let url = format!("{raw}/backgrounds/{}", segment(&file.name));
            let seen = |read| {
                let read = done + read;
                (line.watch.progress)(Progress::Pictures { read, total });
            };
            seen(0);
            let bytes = line.whole(&url, RAW, file.size, &seen)?;
            done += file.size;
            readers.push((file, scope.spawn(move || open(file, &bytes))));
        }
        (line.watch.progress)(Progress::Pictures { read: total, total });
        let joined = readers
            .into_iter()
            .map(|(file, reader)| (file, reader.join().unwrap_or(Ok(Read::Damaged))));
        Ok::<_, ActionError>(joined.collect::<Vec<_>>())
    })?;
    let mut pictures = Vec::new();
    for (file, read) in read {
        match read? {
            Read::Picture(picture) => {
                skips.executable += usize::from(file.executable);
                pictures.push(picture);
            }
            Read::Mismatched => skips.mismatched += 1,
            Read::Damaged => skips.unread += 1,
        }
    }
    line.watch.check()?;
    Ok(pictures)
}

enum Read {
    Picture(Picture),
    Mismatched,
    Damaged,
}

fn open(listed: &RemotePicture, bytes: &[u8]) -> Result<Read, ActionError> {
    let path = Path::new(&listed.name);
    let Ok(real) = images::picture_name(path, bytes) else {
        return Ok(Read::Damaged);
    };
    if raster(Path::new(&real)) != raster(path) {
        return Ok(Read::Mismatched);
    }
    let error = |_| ActionError::io("Cannot keep a private copy of the wallpaper.");
    let mut copy = tempfile::tempfile().map_err(error)?;
    copy.write_all(bytes).map_err(error)?;
    let picture = Picture::fetched(listed.name.clone(), listed.blob.clone(), copy, bytes);
    Ok(picture.map_or(Read::Damaged, Read::Picture))
}
