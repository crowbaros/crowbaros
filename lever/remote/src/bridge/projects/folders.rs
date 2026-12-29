// SPDX-License-Identifier: MIT

use super::{Lookup, Side, refused};
use crate::bridge::{
    ClientRequest as Local, Reply as Received,
    side::{ask, error},
    wire::Reply,
};
use crowbar_fs::new_folder::projects_dir;
use crowbar_ipc::frames::FramedStream;
use crowbar_protocol::lever::{DirListing, DirectoryIdentity};
use rustix::fs::{Mode, OFlags, open};
use std::{
    fs::{self, File},
    io,
    os::fd::AsRawFd,
    path::{Path, PathBuf},
};

const MAX_PATH: usize = 4096;
const MAX_NAME: usize = 255;
const LISTED: usize = 64;
const UNAVAILABLE: &str = "Choose a folder in your home that is not hidden.";

pub(super) struct Place {
    folder: File,
    path: PathBuf,
    shown: String,
}

fn plain(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && name.len() <= MAX_NAME
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
}

fn within(real: &Path, home: &Path) -> Option<String> {
    let shown = real.strip_prefix(home).ok()?.to_str()?;
    (shown.is_empty() || shown.split('/').all(plain)).then(|| shown.to_owned())
}

/// The folder that `path` leads to from `home`, when it and every folder above
/// it are in `home` and in plain sight.
pub(super) fn find(home: &Path, path: &str) -> Option<Place> {
    if path.len() > MAX_PATH || !path.is_empty() && !path.split('/').all(plain) {
        return None;
    }
    let home = home.canonicalize().ok()?;
    let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::CLOEXEC;
    let folder = File::from(open(home.join(path), flags, Mode::empty()).ok()?);
    let real = fs::read_link(format!("/proc/self/fd/{}", folder.as_raw_fd())).ok()?;
    let shown = within(&real, &home)?;
    Some(Place {
        folder,
        shown,
        path: real,
    })
}

impl Place {
    fn identity(&self) -> Option<DirectoryIdentity> {
        DirectoryIdentity::of(&self.folder).ok()
    }

    fn text(&self) -> String {
        self.path.to_string_lossy().into_owned()
    }

    fn list(&self, socket: &mut FramedStream, side: &Side) -> io::Result<Result<DirListing, Received>> {
        let request = Local::ListDirs {
            path: Some(self.text()),
            exact: true,
        };
        Ok(match ask(socket, request, side.deadline)? {
            Received::Dirs(listing) => Ok(listing),
            other => Err(other),
        })
    }
}

pub(super) fn list(side: &Side, view: &Lookup, path: &str) -> io::Result<Reply> {
    let Some(place) = find(&view.home, path) else {
        return Ok(error(UNAVAILABLE));
    };
    let identity = place.identity();
    let mut socket = side.connect(side.deadline)?;
    let listing = match place.list(&mut socket, side)? {
        Ok(listing) => listing,
        Err(other) => return Ok(refused(other, &view.home)),
    };
    if identity.is_none() || listing.identity != identity {
        return Ok(error("This folder changed. Open it again."));
    }
    let inside = |name: &str| {
        let path = if place.shown.is_empty() {
            name.to_owned()
        } else {
            format!("{}/{name}", place.shown)
        };
        find(&view.home, &path).is_some()
    };
    let more = listing.entries.len() >= LISTED;
    let folders = listing.entries.into_iter().map(|entry| entry.name);
    Ok(Reply::Folders {
        folders: folders.filter(|name| inside(name)).collect(),
        repository: listing.repository.is_some_and(|root| Path::new(&root) == place.path),
        path: place.shown,
        more,
    })
}

pub(super) fn opening(home: &Path, path: &str, project: Option<&str>) -> Result<Local, &'static str> {
    let place = find(home, path).ok_or(UNAVAILABLE)?;
    let path = place.text();
    Ok(match project {
        Some(project) => Local::AddProjectFolder {
            project: project.to_owned(),
            path,
        },
        None => Local::OpenProject {
            path,
            create: false,
            expected_identity: Some(place.identity().ok_or(UNAVAILABLE)?),
        },
    })
}

/// Lever puts the project in `Projects` in the home, and makes that folder when
/// there is none.
pub(super) fn making(home: &Path, thread: String, name: String) -> Result<Local, &'static str> {
    if !valid_name(&name) {
        return Err("Choose a project name without a slash or a leading dot.");
    }
    let folder = projects_dir(Path::new(""));
    let missing = home.join(&folder).symlink_metadata();
    let place = if missing.is_err_and(|problem| problem.kind() == io::ErrorKind::NotFound) {
        None
    } else {
        Some(find(home, &folder.to_string_lossy()).ok_or(UNAVAILABLE)?.text())
    };
    Ok(Local::MakeProject {
        thread,
        name: Some(name),
        place,
        path: None,
    })
}

pub(super) fn valid_name(name: &str) -> bool {
    plain(name) && name.trim() == name
}

pub(super) fn creating(home: &Path, parent: &str, name: &str) -> Result<Local, &'static str> {
    if !valid_name(name) {
        return Err("Choose a folder name without a slash or a leading dot.");
    }
    let parent = find(home, parent).ok_or(UNAVAILABLE)?;
    Ok(Local::OpenProject {
        path: parent.path.join(name).to_string_lossy().into_owned(),
        create: true,
        expected_identity: None,
    })
}

#[cfg(test)]
mod tests;
