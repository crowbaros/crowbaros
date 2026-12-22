// SPDX-License-Identifier: MIT
//! A file that has no name in its folder until it is whole.

use rustix::fs::{AtFlags, CWD, Mode, OFlags};
use rustix::io::Errno;
use std::{
    ffi::OsStr,
    fs::{self, File, Permissions},
    io,
    os::{
        fd::AsRawFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// A file being written in the folder it is meant for.
///
/// Where the filesystem can hold a file without a name, nothing is left when the
/// program that writes it is killed or the power goes. Elsewhere, as on a FAT
/// drive, it has a hidden temporary name, which dropping it removes.
#[derive(Debug)]
pub struct Unfinished {
    dir: PathBuf,
    file: File,
    temp: Option<PathBuf>,
}

impl Unfinished {
    /// Start an empty file that only its owner can read.
    pub fn in_dir(dir: &Path) -> io::Result<Self> {
        let mode = Mode::RUSR | Mode::WUSR;
        match rustix::fs::open(dir, OFlags::TMPFILE | OFlags::RDWR | OFlags::CLOEXEC, mode) {
            Ok(file) => Ok(Self {
                dir: dir.to_owned(),
                file: file.into(),
                temp: None,
            }),
            Err(Errno::OPNOTSUPP | Errno::ISDIR | Errno::INVAL | Errno::NOSYS) => Self::hidden(dir),
            Err(error) => Err(error.into()),
        }
    }

    fn hidden(dir: &Path) -> io::Result<Self> {
        let (temp, file) = crate::create_private_temp(dir, "crowbaros-unfinished", 0o600)?;
        Ok(Self {
            dir: dir.to_owned(),
            file,
            temp: Some(temp),
        })
    }

    /// The open file, to hand a program that writes it.
    pub fn file(&self) -> &File {
        &self.file
    }

    /// The file opened again, to read from its start.
    pub fn reader(&self) -> io::Result<File> {
        File::open(self.descriptor())
    }

    fn descriptor(&self) -> String {
        format!("/proc/self/fd/{}", self.file.as_raw_fd())
    }

    /// Whether the file's hidden name, if it has one, still leads to it.
    fn is_at(&self, temp: &Path) -> bool {
        let metadata = self.file.metadata();
        metadata.is_ok_and(|file| crate::placement::item_identity(temp) == Some((file.dev(), file.ino())))
    }

    /// Sync the file, give it `mode`, and then `name` or the first free name after
    /// it. An entry that already has a name keeps it. On an error nothing is left.
    /// Returns where it is and the file, still open.
    pub fn publish(self, name: &OsStr, mode: u32) -> io::Result<(PathBuf, File)> {
        self.file.set_permissions(Permissions::from_mode(mode & 0o777))?;
        self.file.sync_all()?;
        let file = self.file.try_clone()?;
        let path = crate::placement::place_new(&self.dir, name, false, |target| match &self.temp {
            Some(temp) if self.is_at(temp) => crate::placement::rename_noreplace(temp, target),
            Some(_) => Err(io::Error::other("Another file took the place of the one being written")),
            None => {
                rustix::fs::linkat(CWD, self.descriptor(), CWD, target, AtFlags::SYMLINK_FOLLOW).map_err(Into::into)
            }
        })?;
        let _ = crate::sync_parent_dir(&path);
        Ok((path, file))
    }
}

impl Drop for Unfinished {
    fn drop(&mut self) {
        if let Some(temp) = &self.temp
            && self.is_at(temp)
        {
            let _ = fs::remove_file(temp);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<_> = fs::read_dir(dir)
            .unwrap()
            .map(|entry| entry.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn it_has_no_name_until_it_is_whole_and_then_takes_the_first_free_one() {
        type Start = fn(&Path) -> io::Result<Unfinished>;
        for (start, hides) in [(Unfinished::in_dir as Start, false), (Unfinished::hidden, true)] {
            let dir = tempfile::tempdir().unwrap();
            for expected in ["clip.mp4", "clip (copy).mp4", "clip (copy 2).mp4"] {
                let before = entries(dir.path());
                let unfinished = start(dir.path()).unwrap();
                unfinished.file().write_all(expected.as_bytes()).unwrap();
                let during = entries(dir.path());
                assert_eq!(during.len(), before.len() + usize::from(hides));
                assert!(!during.contains(&expected.to_owned()));
                assert_eq!(io::read_to_string(unfinished.reader().unwrap()).unwrap(), expected);

                let (path, file) = unfinished.publish(OsStr::new("clip.mp4"), 0o100_644).unwrap();
                let file = file.metadata().unwrap();
                assert_eq!(crate::placement::item_identity(&path), Some((file.dev(), file.ino())));
                assert_eq!(path, dir.path().join(expected));
                assert_eq!(fs::read_to_string(&path).unwrap(), expected);
                assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o7777, 0o644);
                assert_eq!(entries(dir.path()).len(), before.len() + 1);
            }
        }
    }

    #[test]
    fn a_file_that_someone_put_at_its_hidden_name_is_neither_named_nor_removed() {
        for publishes in [false, true] {
            let dir = tempfile::tempdir().unwrap();
            let unfinished = Unfinished::hidden(dir.path()).unwrap();
            let temp = unfinished.temp.clone().unwrap();
            fs::rename(&temp, dir.path().join("elsewhere")).unwrap();
            fs::write(&temp, b"another").unwrap();
            if publishes {
                assert!(unfinished.publish(OsStr::new("clip.mp4"), 0o644).is_err());
            } else {
                drop(unfinished);
            }
            assert_eq!(fs::read(&temp).unwrap(), b"another");
            assert_eq!(entries(dir.path()).len(), 2);
        }
    }

    #[test]
    fn dropping_it_leaves_nothing_and_a_folder_that_refuses_it_says_so() {
        let dir = tempfile::tempdir().unwrap();
        for start in [Unfinished::in_dir, Unfinished::hidden] {
            let unfinished = start(dir.path()).unwrap();
            unfinished.file().write_all(b"part").unwrap();
            drop(unfinished);
            assert!(entries(dir.path()).is_empty());
        }
        assert_eq!(
            Unfinished::in_dir(&dir.path().join("gone")).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }
}
