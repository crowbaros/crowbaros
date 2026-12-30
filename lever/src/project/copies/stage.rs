use super::{CopyFolder, File, Path, ProjectCopy, ProjectError, Result, failure, identity, open_folder, verify};
use crate::sys;
use rustix::fs::{Dir, Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs;
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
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

pub(super) fn private(directory: &File) -> Result<()> {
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

pub(super) fn copies_folder(path: &Path) -> Result<Option<File>> {
    match open_folder(path) {
        Ok(folder) => private(&folder).map(|()| Some(folder)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) struct Stage {
    parent: File,
    id: String,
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
            id: id.to_owned(),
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
        let directory = match openat(&parent, name.as_str(), DIRECTORY, Mode::empty()) {
            Err(Errno::NOENT) => return Err(gone(path)),
            opened => File::from(opened?),
        };
        private(&directory)?;
        if copy.working.identity != identity(&directory)? {
            return Err(failure("The prepared copy was replaced. Check the project's copies."));
        }
        Ok(Self {
            parent,
            id: copy.id.clone(),
            name,
            directory,
            working: copy.working.clone(),
            discard_on_failure: false,
        })
    }

    pub(super) fn staging_path(&self) -> PathBuf {
        Path::new(&self.working.path).with_file_name(&self.name)
    }

    pub(super) fn prepared(&mut self) -> Result<()> {
        let name = format!("{PREPARED}{}", self.id);
        rename_within(&self.parent, &self.name, &name)?;
        self.name = name;
        self.parent.sync_all()?;
        Ok(())
    }

    pub(super) fn recorded(&mut self) {
        self.discard_on_failure = false;
    }

    pub(super) fn publish<T>(
        &mut self,
        permit: impl Fn() -> Result<()>,
        verify_source: impl FnOnce(&Path, &File) -> Result<T>,
        confirm: impl FnOnce(&T) -> Result<()>,
    ) -> Result<()> {
        permit()?;
        let path = Path::new(&self.working.path);
        let target = path.file_name().ok_or_else(|| failure("Missing copy name."))?;
        self.directory.sync_all()?;
        let staging_path = self.staging_path();
        let guard = verify_source(&staging_path, &self.directory)?;
        verify(&CopyFolder {
            path: staging_path.to_string_lossy().into_owned(),
            identity: self.working.identity.clone(),
        })?;
        permit()?;
        confirm(&guard)?;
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
        drop(guard);
        let _ = self.parent.sync_all();
        Ok(())
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        if self.discard_on_failure
            && let Ok(SetAside::Moved(folder)) = Leftover::set_aside(
                &self.parent,
                &self.name,
                &self.id,
                &self.working.identity,
                File::sync_all,
            )
        {
            let _ = folder.remove();
        }
    }
}

fn gone(path: &Path) -> ProjectError {
    failure(&format!(
        "The files of this copy are gone. Put them back in {}, or use a new key to make another copy.",
        path.display()
    ))
}

pub(crate) struct Leftover {
    parent: File,
    id: String,
    directory: File,
}

pub(crate) enum SetAside {
    Moved(Leftover),
    Gone,
    Replaced,
}

impl SetAside {
    pub(crate) fn folder(self) -> Result<Option<Leftover>> {
        match self {
            Self::Moved(folder) => Ok(Some(folder)),
            Self::Gone => Ok(None),
            Self::Replaced => Err(failure("The copy was replaced. Its folder is kept.")),
        }
    }
}

impl Leftover {
    fn set_aside(
        parent: &File,
        name: &str,
        id: &str,
        expected: &str,
        sync_parent: impl FnOnce(&File) -> std::io::Result<()>,
    ) -> Result<SetAside> {
        let Some(directory) = folder_in(parent, OsStr::new(name))? else {
            return Ok(SetAside::Gone);
        };
        if *expected != identity(&directory)? {
            return Ok(SetAside::Replaced);
        }
        let parent = parent.try_clone()?;
        rename_within(&parent, name, &format!("{REMOVING}{id}"))?;
        sync_parent(&parent)?;
        Ok(SetAside::Moved(Self {
            parent,
            id: id.to_owned(),
            directory,
        }))
    }

    pub(crate) fn id(&self) -> &str {
        &self.id
    }

    pub(crate) fn identity(&self) -> Result<String> {
        Ok(identity(&self.directory)?)
    }

    pub(crate) fn remove(self) -> Result<()> {
        let name = format!("{REMOVING}{}", self.id);
        let found = folder_in(&self.parent, OsStr::new(&name))?.ok_or_else(|| failure("Missing copy folder."))?;
        if identity(&found)? != identity(&self.directory)? {
            return Err(failure("A folder left in Lever's copies was replaced. It is kept."));
        }
        Ok(fs::remove_dir_all(pinned(&self.parent).join(name))?)
    }
}

pub(crate) fn set_aside(copy: &ProjectCopy) -> Result<SetAside> {
    set_aside_with(copy, File::sync_all)
}

pub(crate) fn set_aside_with(
    copy: &ProjectCopy,
    sync_parent: impl Fn(&File) -> std::io::Result<()>,
) -> Result<SetAside> {
    let path = Path::new(&copy.working.path);
    let parent = path.parent().ok_or_else(|| failure("Missing copy folder."))?;
    let Some(parent) = copies_folder(parent)? else {
        return Ok(SetAside::Gone);
    };
    let take = |name: &str| Leftover::set_aside(&parent, name, &copy.id, &copy.working.identity, &sync_parent);
    match take(&format!("{PREPARED}{}", copy.id)) {
        Ok(SetAside::Gone) => take(&copy.id),
        staged => staged,
    }
}

pub(in crate::project) fn present(copies: &Path, id: &str) -> bool {
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return true;
    }
    let absent = |path: PathBuf| {
        path.symlink_metadata()
            .is_err_and(|error| error.kind() == ErrorKind::NotFound)
    };
    !absent(copies.join(format!("{PREPARED}{id}"))) || !absent(copies.join(id))
}

pub(crate) fn leftovers(copies: &Path) -> Result<Vec<Leftover>> {
    leftovers_with(copies, File::sync_all)
}

pub(super) fn leftovers_with(
    copies: &Path,
    sync_parent: impl FnOnce(&File) -> std::io::Result<()>,
) -> Result<Vec<Leftover>> {
    let Some(parent) = copies_folder(copies)? else {
        return Ok(Vec::new());
    };
    let mut names = Vec::new();
    for entry in Dir::read_from(&parent)? {
        names.extend(entry?.file_name().to_str().ok().map(str::to_owned));
    }
    let mut found = Vec::new();
    for name in &names {
        let unfinished = name.strip_prefix(COPYING);
        let Some(id) = unfinished.or_else(|| name.strip_prefix(REMOVING)) else {
            continue;
        };
        let Some(directory) = folder_in(&parent, OsStr::new(name))? else {
            continue;
        };
        if unfinished.is_some() && rename_within(&parent, name, &format!("{REMOVING}{id}")).is_err() {
            continue;
        }
        found.push(Leftover {
            parent: parent.try_clone()?,
            id: id.to_owned(),
            directory,
        });
    }
    if !found.is_empty() {
        sync_parent(&parent)?;
    }
    Ok(found)
}
