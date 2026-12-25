use super::{CopyFolder, File, Path, ProjectCopy, ProjectError, Result, failure, identity, open_folder, verify};
use crate::sys;
use crowbar_protocol::lever::{DirectoryIdentity, same_folder};
use rustix::fs::{Dir, Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with};
use rustix::io::Errno;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::PathBuf;

pub(super) const PRIVATE: Mode = Mode::from_raw_mode(0o700);
pub(super) const DIRECTORY: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

pub(super) fn pinned(directory: &File) -> PathBuf {
    PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()))
}

fn private(directory: &File) -> Result<()> {
    let meta = directory.metadata()?;
    if meta.uid() != sys::current_uid() || meta.mode() & 0o077 != 0 {
        return Err(failure("Lever needs a private copies folder."));
    }
    Ok(())
}

const COPYING: &str = ".copying-";
const PREPARED: &str = ".preparing-";
const REMOVING: &str = ".removing-";

fn rename_within(parent: &File, from: &str, to: &str) -> rustix::io::Result<()> {
    renameat_with(parent, from, parent, to, RenameFlags::NOREPLACE)
}

fn folder_in(parent: &File, name: &OsStr) -> Result<Option<File>> {
    match openat(parent, name, DIRECTORY, Mode::empty()) {
        Ok(directory) => Ok(Some(directory.into())),
        Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn copies_folder(path: &Path) -> Result<Option<File>> {
    match open_folder(path) {
        Ok(folder) => private(&folder).map(|()| Some(folder)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) struct Stage {
    parent: File,
    name: String,
    pub(super) directory: File,
    pub(super) working: CopyFolder,
    discard_on_failure: bool,
}

impl Stage {
    pub(super) fn new(state: &Path, id: &str) -> Result<Self> {
        let root = open_folder(state)?;
        if let Err(err) = mkdirat(&root, "copies", PRIVATE)
            && err != Errno::EXIST
        {
            return Err(err.into());
        }
        let parent = File::from(openat(&root, "copies", DIRECTORY, Mode::empty())?);
        private(&parent)?;
        let path = state.join("copies").join(id);
        let path = path
            .to_str()
            .filter(|p| super::text(p, super::MAX_PATH))
            .ok_or_else(|| failure("The copy needs a displayable working path."))?
            .to_owned();
        let name = format!("{COPYING}{id}");
        mkdirat(&parent, name.as_str(), PRIVATE)?;
        let directory = File::from(openat(&parent, name.as_str(), DIRECTORY, Mode::empty())?);
        let working = CopyFolder {
            path,
            identity: identity(&directory)?,
        };
        Ok(Self {
            parent,
            name,
            directory,
            working,
            discard_on_failure: true,
        })
    }

    pub(super) fn reopen(copy: &ProjectCopy) -> Result<Self> {
        let path = Path::new(&copy.working.path);
        let parent = open_folder(path.parent().ok_or_else(|| failure("Missing copy folder."))?)?;
        private(&parent)?;
        let name = format!("{PREPARED}{}", copy.id);
        let directory = File::from(openat(&parent, name.as_str(), DIRECTORY, Mode::empty())?);
        private(&directory)?;
        if !same_folder(&copy.working.identity, &identity(&directory)?) {
            return Err(failure("The prepared copy was replaced. Check the project's copies."));
        }
        Ok(Self {
            parent,
            name,
            directory,
            working: copy.working.clone(),
            discard_on_failure: false,
        })
    }

    pub(super) fn staging_path(&self) -> PathBuf {
        Path::new(&self.working.path).with_file_name(&self.name)
    }

    pub(super) fn prepared(&mut self, id: &str) -> Result<()> {
        let name = format!("{PREPARED}{id}");
        rename_within(&self.parent, &self.name, &name)?;
        self.name = name;
        self.parent.sync_all()?;
        Ok(())
    }

    pub(super) fn publish(&mut self) -> Result<()> {
        let path = Path::new(&self.working.path);
        let target = path.file_name().ok_or_else(|| failure("Missing copy name."))?;
        self.directory.sync_all()?;
        verify(&CopyFolder {
            path: self.staging_path().to_string_lossy().into_owned(),
            identity: self.working.identity.clone(),
        })?;
        renameat_with(
            &self.parent,
            self.name.as_str(),
            &self.parent,
            target,
            RenameFlags::NOREPLACE,
        )
        .map_err(|err| {
            if err == Errno::EXIST {
                failure("The copy destination is occupied. Nothing was replaced.")
            } else {
                ProjectError::from(err)
            }
        })?;
        self.discard_on_failure = false;
        let _ = self.parent.sync_all();
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if self.discard_on_failure {
            let path = pinned(&self.parent).join(&self.name);
            if DirectoryIdentity::at(&path).is_ok_and(|found| found.0 == self.working.identity) {
                let _ = fs::remove_dir_all(path);
            }
        }
    }
}

pub(crate) struct Leftover {
    parent: File,
    name: OsString,
    directory: File,
}

impl Leftover {
    pub(crate) fn remove(self) -> Result<()> {
        let path = pinned(&self.parent).join(&self.name);
        if DirectoryIdentity::at(&path)?.0 != identity(&self.directory)? {
            return Err(failure("A folder left in Lever's copies was replaced. It is kept."));
        }
        Ok(fs::remove_dir_all(path)?)
    }
}

pub(crate) fn set_aside(copy: &ProjectCopy) -> Result<Option<Leftover>> {
    let path = Path::new(&copy.working.path);
    let parent = path.parent().ok_or_else(|| failure("Missing copy folder."))?;
    let Some(parent) = copies_folder(parent)? else {
        return Ok(None);
    };
    for name in [copy.id.clone(), format!("{PREPARED}{}", copy.id)] {
        let Some(directory) = folder_in(&parent, OsStr::new(&name))? else {
            continue;
        };
        if !same_folder(&copy.working.identity, &identity(&directory)?) {
            return Err(failure("The copy was replaced. Its folder is kept."));
        }
        let leaving = format!("{REMOVING}{}", copy.id);
        rename_within(&parent, &name, &leaving)?;
        return Ok(Some(Leftover {
            parent,
            name: leaving.into(),
            directory,
        }));
    }
    Ok(None)
}

pub(crate) fn leftovers(copies: &Path) -> Result<Vec<Leftover>> {
    let Some(parent) = copies_folder(copies)? else {
        return Ok(Vec::new());
    };
    let mut found = Vec::new();
    for entry in Dir::read_from(&parent)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if ![COPYING, REMOVING]
            .iter()
            .any(|left| name.as_bytes().starts_with(left.as_bytes()))
        {
            continue;
        }
        if let Some(directory) = folder_in(&parent, name)? {
            found.push(Leftover {
                parent: parent.try_clone()?,
                name: name.to_owned(),
                directory,
            });
        }
    }
    Ok(found)
}
