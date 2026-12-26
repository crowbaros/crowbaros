use super::deadline::Deadline;
use super::place::clear;
use crate::sys;
use crowbar_ipc::root_helper::SystemFile;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

const CHUNK: u64 = 4 << 20;

pub(super) struct Staged {
    folder: File,
    person: u32,
}

fn opened(file: &File) -> PathBuf {
    Path::new("/proc/self/fd").join(file.as_raw_fd().to_string())
}

fn look_at(path: &Path, flags: i32) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_PATH | libc::O_NOFOLLOW | flags)
        .open(path)
}

fn is_fuse(mount: u64) -> io::Result<bool> {
    let mounts = fs::read("/proc/self/mountinfo")?;
    let mounts = String::from_utf8_lossy(&mounts);
    let id = mount.to_string();
    let line = mounts.lines().find(|line| line.split(' ').next() == Some(&id));
    let kind = line
        .and_then(|line| line.split_once(" - "))
        .and_then(|(_, rest)| rest.split(' ').next())
        .ok_or_else(|| io::Error::other("it is on a file system that is not mounted here"))?;
    Ok(matches!(kind, "fuse" | "fuseblk") || kind.starts_with("fuse."))
}

fn beneath(folder: &File, name: impl AsRef<Path>, flags: i32) -> io::Result<File> {
    let entry = look_at(&opened(folder).join(name), flags)?;
    let mount = sys::mount_of(&entry)?;
    if mount != sys::mount_of(folder)? && is_fuse(mount)? {
        return Err(io::Error::other("it is on a FUSE file system"));
    }
    Ok(entry)
}

impl Staged {
    pub(super) fn open(path: &Path, person: u32) -> io::Result<Self> {
        let not_absolute = || io::Error::other("the folder that holds them must be an absolute path");
        let mut parts = path.components();
        if parts.next() != Some(Component::RootDir) {
            return Err(not_absolute());
        }
        let mut folder = look_at(Path::new("/"), libc::O_DIRECTORY)?;
        for part in parts {
            let Component::Normal(name) = part else {
                return Err(not_absolute());
            };
            folder = beneath(&folder, name, libc::O_DIRECTORY)?;
        }
        Self::refuse_another_s(&folder, person)?;
        Ok(Self { folder, person })
    }

    fn refuse_another_s(folder: &File, person: u32) -> io::Result<()> {
        if folder.metadata()?.uid() == person {
            return Ok(());
        }
        Err(io::Error::other("a folder that holds them is not the person's own"))
    }

    fn file(&self, path: &str) -> io::Result<(File, u64)> {
        let (folders, name) = path.rsplit_once('/').unwrap_or(("", path));
        let mut folder = self.folder.try_clone()?;
        for part in folders.split('/').filter(|part| !part.is_empty()) {
            folder = beneath(&folder, part, libc::O_DIRECTORY)?;
            Self::refuse_another_s(&folder, self.person)?;
        }
        let file = beneath(&folder, name, 0)?;
        let meta = file.metadata()?;
        if !meta.is_file() || meta.uid() != self.person {
            return Err(io::Error::other("it is no file of the person's own"));
        }
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(opened(&file))?;
        Ok((file, meta.len()))
    }

    fn each_within(
        &self,
        files: &[SystemFile],
        bytes: u64,
        each: &mut dyn FnMut(&SystemFile, io::Take<File>) -> io::Result<()>,
    ) -> io::Result<u64> {
        let mut left = bytes;
        for listed in files {
            let (file, size) = self
                .file(&listed.path)
                .map_err(|error| io::Error::new(error.kind(), format!("{}: {error}", listed.path)))?;
            left = left
                .checked_sub(size)
                .ok_or_else(|| io::Error::other(format!("they are more than the {bytes} bytes CrowbarOS lists")))?;
            each(listed, file.take(size))?;
        }
        Ok(left)
    }

    pub(super) fn holds(&self, files: &[SystemFile], bytes: u64) -> io::Result<()> {
        match self.each_within(files, bytes, &mut |_, _| Ok(()))? {
            0 => Ok(()),
            left => Err(io::Error::other(format!(
                "they are {} bytes, not the {bytes} CrowbarOS lists",
                bytes - left
            ))),
        }
    }

    pub(super) fn copy(&self, files: &[SystemFile], bytes: u64, into: &Path, deadline: Deadline) -> io::Result<()> {
        clear(into)?;
        fs::DirBuilder::new().mode(0o700).create(into)?;
        self.each_within(files, bytes, &mut |listed, mut from| {
            let to = into.join(&listed.path);
            if let Some(folder) = to.parent() {
                fs::create_dir_all(folder)?;
            }
            let mut copy = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&to)?;
            while io::copy(&mut from.by_ref().take(CHUNK), &mut copy)? > 0 {
                deadline.check()?;
            }
            Ok(())
        })?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_or_a_folder_in_it_of_another_account_is_not_read() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("lib")).unwrap();
        for file in ["example", "lib/one.so"] {
            fs::write(dir.path().join(file), "x").unwrap();
        }
        let own = fs::metadata(dir.path()).unwrap().uid();
        let staged = |person| Staged {
            folder: File::open(dir.path()).unwrap(),
            person,
        };
        for (path, why) in [
            ("example", "it is no file of the person's own"),
            ("lib/one.so", "a folder that holds them is not the person's own"),
        ] {
            staged(own).file(path).unwrap();
            assert_eq!(staged(own + 1).file(path).unwrap_err().to_string(), why);
        }
    }
}
