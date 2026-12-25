// SPDX-License-Identifier: MIT
//! Takes the named files out of a verified archive, with Base's `tar` and `unzip`.

use super::{
    catalog::{Archive, Take},
    store::{self, APPS, Content, Piece},
};
use crate::ActionError;
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs,
    io::{self, Read, Write},
    path::{Component, Path},
    process::{Command, Stdio},
};
use tempfile::TempDir;

const TAR_PATH: &str = "/usr/bin/tar";
const UNZIP_PATH: &str = "/usr/bin/unzip";
const MOST_FONT_BYTES: u64 = 64 << 20;
const MOST_ICONS: usize = 20_000;
const MOST_ICON_BYTES: u64 = 64 << 20;
const LICENSE: &str = "LICENSE.txt";

pub(super) fn take(bytes: Vec<u8>, take: &Take) -> Result<Vec<Piece>, ActionError> {
    match take {
        Take::File(name) => Ok(vec![Piece::new(*name, bytes)]),
        Take::Files(archive, names) => {
            let from = open(|into| match archive {
                Archive::TarXz => tar(&bytes, "--xz", names, into),
                Archive::Zip => unzip(&bytes, names, into),
            })?;
            names
                .iter()
                .map(|name| file(&from.path().join(name), MOST_FONT_BYTES).map(|bytes| Piece::new(*name, bytes)))
                .collect()
        }
        Take::Icons { folders, license } => {
            let mut members = folders.to_vec();
            members.push(license);
            let from = open(|into| tar(&bytes, "--gzip", &members, into))?;
            let mut icons = Icons {
                pieces: vec![Piece::new(LICENSE, file(&from.path().join(license), 1 << 20)?)],
                names: BTreeSet::new(),
                left: (MOST_ICONS, MOST_ICON_BYTES),
            };
            for folder in *folders {
                icons.add(&from.path().join(folder))?;
            }
            Ok(icons.pieces)
        }
    }
}

fn damaged() -> ActionError {
    ActionError::conflict("The download could not be unpacked. Nothing was installed.")
}

fn open(unpack: impl FnOnce(&Path) -> io::Result<bool>) -> Result<TempDir, ActionError> {
    let into = tempfile::Builder::new()
        .prefix("crowbaros-pack-")
        .tempdir()
        .map_err(|error| store::failure(&error))?;
    match unpack(into.path()) {
        Ok(true) => Ok(into),
        Ok(false) if full(into.path()) => Err(store::failure(&io::ErrorKind::StorageFull.into())),
        Ok(false) => Err(damaged()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            Err(ActionError::unavailable("tar or unzip is missing from this system."))
        }
        Err(error) => Err(store::failure(&error)),
    }
}

fn full(folder: &Path) -> bool {
    rustix::fs::statvfs(folder).is_ok_and(|disk| disk.f_bavail.saturating_mul(disk.f_frsize) < 1 << 20)
}

fn quiet(command: &mut Command) -> &mut Command {
    command
        .env_clear()
        .env("PATH", "/usr/bin")
        .env("LC_ALL", "C")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
}

fn tar(bytes: &[u8], format: &str, members: &[&str], into: &Path) -> io::Result<bool> {
    let mut command = Command::new(TAR_PATH);
    let mut child = quiet(&mut command)
        .args(["--extract", format, "--file", "-", "--directory"])
        .arg(into)
        .args(["--no-same-owner", "--no-same-permissions", "--"])
        .args(members)
        .stdin(Stdio::piped())
        .spawn()?;
    if let Some(mut input) = child.stdin.take() {
        let _ = input.write_all(bytes);
    }
    child.wait().map(|status| status.success())
}

fn unzip(bytes: &[u8], members: &[&str], into: &Path) -> io::Result<bool> {
    let archive = into.join("download.zip");
    fs::write(&archive, bytes)?;
    let mut command = Command::new(UNZIP_PATH);
    let status = quiet(&mut command)
        .args(["-qq", "-n"])
        .arg(&archive)
        .args(members)
        .arg("-d")
        .arg(into)
        .stdin(Stdio::null())
        .status()?;
    Ok(status.success())
}

fn file(path: &Path, most: u64) -> Result<Vec<u8>, ActionError> {
    let (parent, name) = path.parent().zip(path.file_name()).ok_or_else(damaged)?;
    let (file, _) =
        crowbar_fs::open_regular_beneath_nofollow(parent, Path::new(name), Some(most)).map_err(|_| damaged())?;
    let mut bytes = Vec::new();
    file.take(most).read_to_end(&mut bytes).map_err(|_| damaged())?;
    Ok(bytes)
}

fn alias(target: &Path) -> bool {
    drawing(target.as_os_str()) && matches!(target.components().collect::<Vec<_>>()[..], [Component::Normal(_)])
}

fn drawing(name: &OsStr) -> bool {
    let path = Path::new(name);
    !path.as_os_str().as_encoded_bytes().starts_with(b".")
        && path
            .extension()
            .is_some_and(|kind| kind.eq_ignore_ascii_case("svg") || kind.eq_ignore_ascii_case("png"))
}

struct Icons {
    pieces: Vec<Piece>,
    names: BTreeSet<String>,
    left: (usize, u64),
}

impl Icons {
    fn add(&mut self, from: &Path) -> Result<(), ActionError> {
        for entry in from.read_dir().map_err(|_| damaged())? {
            let entry = entry.map_err(|_| damaged())?;
            let path = entry.path();
            let meta = path.symlink_metadata().map_err(|_| damaged())?;
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if !drawing(OsStr::new(&name)) || self.names.contains(&name) {
                continue;
            }
            self.left.0 = self.left.0.checked_sub(1).ok_or_else(damaged)?;
            let mut piece = Piece::new(format!("{APPS}/{name}"), Vec::new());
            if meta.is_symlink() {
                let target = fs::read_link(&path).map_err(|_| damaged())?;
                let Some(target) = target.to_str().filter(|target| alias(Path::new(target))) else {
                    continue;
                };
                piece.content = Content::Link(target.to_owned());
            } else if meta.is_file() && meta.len() <= crate::apps::MAX_SVG_ICON_BYTES {
                self.left.1 = self.left.1.checked_sub(meta.len()).ok_or_else(damaged)?;
                piece.content = Content::Bytes(file(&path, meta.len())?);
            } else {
                continue;
            }
            self.names.insert(name);
            self.pieces.push(piece);
        }
        Ok(())
    }
}
