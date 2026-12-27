use super::deadline::Deadline;
use crate::sys;
use crowbar_ipc::root_helper::SystemFile;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Read, Write};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, chown};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime};

const ASIDE: &str = ".crowbar-";
const ROOM_TO_SPARE: u64 = 64 << 20;
const BETWEEN_LOOKS: Duration = Duration::from_millis(10);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Identity {
    inode: u64,
    made: SystemTime,
}

pub(super) fn aside(target: &Path, name: &str) -> PathBuf {
    target.with_file_name(format!("{ASIDE}{name}"))
}

pub(crate) fn is_beside(ran: &Path, program: &Path) -> bool {
    let (mut ran, mut program) = (ran.components(), program.components());
    let differs = ran.by_ref().zip(program.by_ref()).find(|(ran, program)| ran != program);
    differs.is_some_and(|(folder, _)| folder.as_os_str().as_bytes().starts_with(ASIDE.as_bytes()))
        && ran.clone().next().is_some()
        && ran.as_path() == program.as_path()
}

pub(super) fn is_there(target: &Path) -> io::Result<bool> {
    match fs::symlink_metadata(target) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(false),
        Ok(meta) if meta.is_dir() => Ok(true),
        Ok(_) => Err(io::Error::other("it is no folder")),
        Err(error) => Err(error),
    }
}

pub(super) fn clear(folder: &Path) -> io::Result<()> {
    if !is_there(folder)? {
        return Ok(());
    }
    refuse_a_mount(folder)?;
    fs::remove_dir_all(folder)?;
    sys::sync_disk_of(&File::open(folder.parent().unwrap_or(folder))?)
}

pub(super) fn refuse_a_mount(folder: &Path) -> io::Result<()> {
    walk(folder, &mut |_, _| Ok(true)).map(|_| ())
}

pub(super) fn identity(folder: &Path) -> io::Result<Option<Identity>> {
    let meta = match fs::symlink_metadata(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        meta => meta?,
    };
    refuse_another_mount(mount_of(folder.parent().unwrap_or(folder))?, folder)?;
    Ok(Some(Identity {
        inode: meta.ino(),
        made: meta.created()?,
    }))
}

pub(super) fn check_room(target: &Path, bytes: u64) -> io::Result<()> {
    let folder = target.parent().unwrap_or(target);
    let free = sys::free_on_disk_of(&File::open(folder)?)?;
    let needed = bytes.saturating_add(ROOM_TO_SPARE);
    if free < needed {
        return Err(io::Error::other(format!(
            "it needs {} MiB, and {} MiB are free",
            needed >> 20,
            free >> 20
        )));
    }
    Ok(())
}

fn mount_of(path: &Path) -> io::Result<u64> {
    let entry = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW)
        .open(path)?;
    sys::mount_of(&entry)
}

type EachEntry<'a> = &'a mut dyn FnMut(&Path, bool) -> io::Result<bool>;

fn walk(folder: &Path, goes_on: EachEntry<'_>) -> io::Result<bool> {
    walk_on(mount_of(folder.parent().unwrap_or(folder))?, folder, goes_on)
}

fn refuse_another_mount(mount: u64, path: &Path) -> io::Result<()> {
    if mount_of(path)? == mount {
        return Ok(());
    }
    Err(io::Error::new(
        io::ErrorKind::ResourceBusy,
        format!("something is mounted at {}. Unmount it first", path.display()),
    ))
}

fn walk_on(mount: u64, folder: &Path, goes_on: EachEntry<'_>) -> io::Result<bool> {
    refuse_another_mount(mount, folder)?;
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let is_folder = entry.file_type()?.is_dir();
        refuse_another_mount(mount, &entry.path())?;
        if !goes_on(&entry.path(), is_folder)? || is_folder && !walk_on(mount, &entry.path(), goes_on)? {
            return Ok(false);
        }
    }
    Ok(true)
}

pub(super) fn others(target: &Path, listed: &BTreeSet<&str>, most: usize) -> io::Result<Option<Vec<String>>> {
    let mut others = Vec::new();
    let saw_all = walk(target, &mut |path, is_folder| {
        let path = path.strip_prefix(target).unwrap_or(path);
        if !is_folder && path.to_str().is_none_or(|path| !listed.contains(path)) {
            others.push(path.to_string_lossy().into_owned());
        }
        Ok(others.len() <= most)
    })?;
    others.sort();
    Ok(saw_all.then_some(others))
}

fn sha256sum(args: &[&str], folder: &Path, input: &[u8], deadline: Deadline) -> io::Result<(bool, String)> {
    let mut child = Command::new("/usr/bin/sha256sum")
        .args(args)
        .current_dir(folder)
        .env("LC_ALL", "C")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let (stdin, stdout) = (child.stdin.take(), child.stdout.take());
    std::thread::scope(|scope| {
        scope.spawn(move || stdin.map(|mut stdin| stdin.write_all(input)));
        let said = scope.spawn(move || {
            let mut said = Vec::new();
            let read = stdout.map(|mut stdout| stdout.read_to_end(&mut said));
            read.transpose().map(|_| String::from_utf8_lossy(&said).into_owned())
        });
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if let Err(late) = deadline.check() {
                child.kill()?;
                child.wait()?;
                return Err(late);
            }
            std::thread::sleep(BETWEEN_LOOKS);
        };
        let said = said.join().map_err(|_| io::Error::other("sha256sum was not read"))??;
        Ok((status.success(), said))
    })
}

pub(super) fn sha256_of(text: &str) -> io::Result<String> {
    let (is_done, said) = sha256sum(&[], Path::new("/"), text.as_bytes(), Deadline::NONE)?;
    match said.split_whitespace().next() {
        Some(hex) if is_done => Ok(hex.to_string()),
        _ => Err(io::Error::other("sha256sum failed")),
    }
}

fn mismatch(files: &[SystemFile], folder: &Path, deadline: Deadline) -> io::Result<Option<String>> {
    let sums: String = files
        .iter()
        .map(|file| format!("{}  {}\n", file.sha256, file.path))
        .collect();
    let args = ["--check", "--strict", "--quiet"];
    let (is_whole, said) = sha256sum(&args, folder, sums.as_bytes(), deadline)?;
    if is_whole {
        return Ok(None);
    }
    let failed: Vec<(&str, &str)> = said.lines().filter_map(|line| line.rsplit_once(": ")).collect();
    if let Some((path, _)) = failed.iter().find(|(_, why)| *why == "FAILED") {
        return Ok(Some((*path).to_string()));
    }
    Err(io::Error::other(failed.first().map_or_else(
        || "sha256sum failed".into(),
        |(path, _)| format!("{path} cannot be read"),
    )))
}

pub(super) fn check(files: &[SystemFile], folder: &Path, deadline: Deadline) -> io::Result<()> {
    match mismatch(files, folder, deadline)? {
        None => Ok(()),
        Some(path) => Err(io::Error::other(format!("{path} is not the file CrowbarOS lists"))),
    }
}

pub(super) fn own(path: &Path, (user, group): (u32, u32), mode: u32) -> io::Result<()> {
    chown(path, Some(user), Some(group))?;
    fs::set_permissions(path, Permissions::from_mode(mode))
}

pub(super) fn own_folders(folder: &Path, owner: (u32, u32)) -> io::Result<()> {
    walk(folder, &mut |path, is_folder| {
        if is_folder {
            own(path, owner, 0o755)?;
        }
        Ok(true)
    })?;
    own(folder, owner, 0o755)
}

pub(super) fn swap(
    aside: &Path,
    target: &Path,
    was: Option<Identity>,
    holds_both: &File,
    deadline: Deadline,
) -> io::Result<()> {
    sys::sync_disk_of(holds_both)?;
    deadline.check()?;
    if identity(target)? != was {
        return Err(io::Error::other("something else changed its folder meanwhile"));
    }
    if was.is_some() {
        sys::exchange(aside, target)?;
    } else {
        sys::move_to_new(aside, target)?;
    }
    holds_both.sync_all()
}

pub(super) fn is_whole(target: &Path, files: &[(&SystemFile, Option<u32>)], user: u32) -> io::Result<bool> {
    let is_owned = |(file, group): &(&SystemFile, Option<u32>)| {
        let meta = match fs::symlink_metadata(target.join(&file.path)) {
            Err(error) if matches!(error.kind(), io::ErrorKind::NotFound | io::ErrorKind::NotADirectory) => {
                return Ok(false);
            }
            meta => meta?,
        };
        Ok::<_, io::Error>(
            meta.is_file()
                && meta.uid() == user
                && Some(meta.gid()) == *group
                && meta.mode() & 0o7777 == file.mode.bits(),
        )
    };
    for file in files {
        if !is_owned(file)? {
            return Ok(false);
        }
    }
    let listed: Vec<SystemFile> = files.iter().map(|(file, _)| (*file).clone()).collect();
    Ok(mismatch(&listed, target, Deadline::NONE)?.is_none())
}
