use super::{CopyFolder, File, Path, ProjectCopy, ProjectError, Result, failure, git, identity, open_folder, verify};
use crate::sys;
use rustix::fs::{Mode, OFlags, RenameFlags, mkdirat, openat, renameat_with};
use rustix::io::Errno;
use std::fs;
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

fn private(directory: &File) -> Result<()> {
    let meta = directory.metadata()?;
    if meta.uid() != sys::current_uid() || meta.mode() & 0o077 != 0 {
        return Err(failure("Lever needs a private copies folder."));
    }
    Ok(())
}

fn staging_name(id: &str) -> String {
    format!(".preparing-{id}")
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
        let name = staging_name(id);
        mkdirat(&parent, name.as_str(), PRIVATE)?;
        let directory = File::from(openat(&parent, name.as_str(), DIRECTORY, Mode::empty())?);
        let working = CopyFolder {
            path,
            identity: identity(&directory.metadata()?),
        };
        Ok(Self {
            parent,
            name,
            directory,
            working,
            discard_on_failure: true,
        })
    }

    pub(super) fn recover(copy: &ProjectCopy) -> Result<()> {
        let path = Path::new(&copy.working.path);
        let parent = open_folder(path.parent().ok_or_else(|| failure("Missing copy folder."))?)?;
        private(&parent)?;
        let name = staging_name(&copy.id);
        let directory = File::from(openat(&parent, name.as_str(), DIRECTORY, Mode::empty())?);
        private(&directory)?;
        if identity(&directory.metadata()?) != copy.working.identity {
            return Err(failure("The prepared copy was replaced. Check the project's copies."));
        }
        if let Some(git) = &copy.git {
            git::verify_branch(&path.with_file_name(&name), &git.branch)?;
        }
        verify(&copy.source)?;
        Self {
            parent,
            name,
            directory,
            working: copy.working.clone(),
            discard_on_failure: false,
        }
        .publish()
    }

    pub(super) fn publish(&mut self) -> Result<()> {
        let path = Path::new(&self.working.path);
        let target = path.file_name().ok_or_else(|| failure("Missing copy name."))?;
        let staging = path.with_file_name(&self.name);
        self.directory.sync_all()?;
        verify(&CopyFolder {
            path: staging.to_string_lossy().into_owned(),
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
            if path
                .symlink_metadata()
                .is_ok_and(|m| m.is_dir() && identity(&m) == self.working.identity)
            {
                let _ = fs::remove_dir_all(path);
            }
        }
    }
}
