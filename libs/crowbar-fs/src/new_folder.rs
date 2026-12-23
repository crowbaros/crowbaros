// SPDX-License-Identifier: MIT
use rustix::fs::{Access, Mode, OFlags};
use std::{
    ffi::OsStr,
    fmt, fs, io,
    os::{fd::OwnedFd, unix::fs::MetadataExt},
    path::{Path, PathBuf},
};

/// The most bytes a folder's name can hold.
pub const MAX_NAME_BYTES: usize = libc::NAME_MAX as usize;

/// Where Lever puts a new project folder or a clone until the person chooses another parent folder.
pub const PROJECTS_PLACE: &str = "~/Projects";

/// [`PROJECTS_PLACE`] in the home folder `home`.
pub fn projects_dir(home: &Path) -> PathBuf {
    home.join(PROJECTS_PLACE.trim_start_matches("~/"))
}

/// Why a new folder cannot go where it was asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NewFolderError {
    MissingParent(PathBuf),
    BrokenLink(PathBuf),
    NotAFolder(PathBuf),
    NotWritable(PathBuf),
    Unavailable(PathBuf),
    LongName,
    Occupied(PathBuf),
}

impl fmt::Display for NewFolderError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingParent(path) => {
                write!(
                    f,
                    "{} does not exist. Choose an existing parent folder.",
                    path.display()
                )
            }
            Self::BrokenLink(path) => write!(
                f,
                "{} is a link to a missing folder. Choose another parent folder.",
                path.display()
            ),
            Self::NotAFolder(path) => {
                write!(f, "{} is not a folder. Choose another parent folder.", path.display())
            }
            Self::NotWritable(path) => write!(
                f,
                "You cannot create folders in {}. Choose another parent folder.",
                path.display()
            ),
            Self::Unavailable(path) => {
                write!(f, "Could not open {}. Check the folder and try again.", path.display())
            }
            Self::LongName => f.write_str("Choose a shorter folder name."),
            Self::Occupied(path) => write!(
                f,
                "{} already exists. Choose another name or open the existing folder.",
                path.display()
            ),
        }
    }
}

impl std::error::Error for NewFolderError {}

/// A parent folder that can take a new folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewFolderParent {
    path: PathBuf,
    missing: bool,
}

impl NewFolderParent {
    /// Checks that `parent` is a folder the person can write to. A missing [`projects_dir`] passes,
    /// for [`NewFolderParent::create_missing`] to make. A refusal names the folder as `parent` spells it.
    pub fn check(parent: &Path, home: &Path) -> Result<Self, NewFolderError> {
        let unreachable = |err: &io::Error, path: &Path| match err.kind() {
            io::ErrorKind::NotADirectory => NewFolderError::NotAFolder(path.to_owned()),
            _ => NewFolderError::Unavailable(path.to_owned()),
        };
        let (path, missing) = match parent.canonicalize() {
            Ok(real) => (real, false),
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(unreachable(&err, parent)),
            Err(_) if parent.symlink_metadata().is_ok() => return Err(NewFolderError::BrokenLink(parent.to_owned())),
            Err(_) => {
                let real = home.canonicalize().map(|home| projects_dir(&home));
                match real {
                    Ok(real) if parent == real || parent == projects_dir(home) => (real, true),
                    _ => return Err(NewFolderError::MissingParent(parent.to_owned())),
                }
            }
        };
        let holder = |path: &Path| match path.parent() {
            Some(above) if missing => above.to_owned(),
            _ => path.to_owned(),
        };
        let real = holder(&path);
        if !real.is_dir() {
            return Err(NewFolderError::NotAFolder(holder(parent)));
        }
        if rustix::fs::access(&real, Access::WRITE_OK | Access::EXEC_OK).is_err() {
            return Err(NewFolderError::NotWritable(holder(parent)));
        }
        Ok(Self { path, missing })
    }

    /// The parent folder with every link in its path resolved.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether [`NewFolderParent::create_missing`] has a folder to make.
    pub fn is_missing(&self) -> bool {
        self.missing
    }

    /// Makes the parent folder when it is missing, and returns the one it made.
    pub fn create_missing(&self) -> io::Result<Option<MadeFolder>> {
        self.missing.then(|| MadeFolder::create(&self.path)).transpose()
    }

    /// The path of a new folder named `name` in here. Anything already there refuses it, even a broken link.
    pub fn vacant(&self, name: &OsStr) -> Result<PathBuf, NewFolderError> {
        if name.len() > MAX_NAME_BYTES {
            return Err(NewFolderError::LongName);
        }
        let path = self.path.join(name);
        match path.symlink_metadata() {
            Ok(_) => Err(NewFolderError::Occupied(path)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(path),
            Err(_) => Err(NewFolderError::Unavailable(self.path.clone())),
        }
    }
}

/// A folder this process made, held open so that no other folder can be taken for it.
#[derive(Debug)]
pub struct MadeFolder {
    path: PathBuf,
    folder: OwnedFd,
}

impl MadeFolder {
    fn create(path: &Path) -> io::Result<Self> {
        fs::create_dir(path)?;
        let flags = OFlags::PATH | OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC;
        Ok(Self {
            path: path.to_owned(),
            folder: rustix::fs::open(path, flags, Mode::empty())?,
        })
    }

    /// Removes the folder when it is empty and still at the path it was made at.
    pub fn remove_unused(self) -> io::Result<()> {
        let made = rustix::fs::fstat(&self.folder)?;
        let there = self.path.symlink_metadata()?;
        if (there.dev(), there.ino()) == (made.st_dev, made.st_ino) {
            fs::remove_dir(&self.path)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn home() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let home = dir.path().canonicalize().unwrap();
        (dir, home)
    }

    #[test]
    fn only_the_default_parent_can_be_missing_and_it_is_made_once() {
        let (_dir, home) = home();
        let default = projects_dir(&home);
        assert_eq!(default, home.join("Projects"));
        let parent = NewFolderParent::check(&default, &home).unwrap();
        assert!(parent.is_missing() && !default.exists());
        assert_eq!(parent.vacant(OsStr::new("Book")).unwrap(), default.join("Book"));
        assert!(parent.create_missing().unwrap().is_some());
        let made = NewFolderParent::check(&default, &home).unwrap();
        assert!(!made.is_missing());
        assert!(made.create_missing().unwrap().is_none());
        let alias = home.join("Alias");
        symlink(&home, &alias).unwrap();
        fs::remove_dir(&default).unwrap();
        for parent in [projects_dir(&alias), default.clone()] {
            let parent = NewFolderParent::check(&parent, &alias).unwrap();
            assert!(parent.is_missing() && parent.path() == default);
        }
        for missing in [home.join("Code"), default.join("Deep")] {
            assert_eq!(
                NewFolderParent::check(&missing, &home),
                Err(NewFolderError::MissingParent(missing))
            );
        }
    }

    #[test]
    fn only_the_same_empty_folder_is_removed_again() {
        let (_dir, home) = home();
        let default = projects_dir(&home);
        let make = || {
            let parent = NewFolderParent::check(&default, &home).unwrap();
            parent.create_missing().unwrap().unwrap()
        };
        make().remove_unused().unwrap();
        assert!(!default.exists());
        let made = make();
        fs::write(default.join("notes"), "Keep").unwrap();
        assert!(made.remove_unused().is_err());
        assert!(default.join("notes").exists());
        fs::rename(&default, home.join("Kept")).unwrap();
        let made = make();
        fs::rename(&default, home.join("Moved")).unwrap();
        fs::create_dir(&default).unwrap();
        made.remove_unused().unwrap();
        assert!(default.is_dir() && home.join("Moved").is_dir());
    }

    #[test]
    fn a_link_resolves_to_the_folder_behind_it_and_a_broken_one_is_named() {
        let (_dir, home) = home();
        let real = home.join(".shelf");
        fs::create_dir(&real).unwrap();
        symlink(&real, home.join("Code")).unwrap();
        assert_eq!(NewFolderParent::check(&home.join("Code"), &home).unwrap().path(), real);
        let default = projects_dir(&home);
        symlink(home.join("Gone"), &default).unwrap();
        assert_eq!(
            NewFolderParent::check(&default, &home),
            Err(NewFolderError::BrokenLink(default))
        );
    }

    #[test]
    fn a_file_and_a_folder_the_person_cannot_write_to_are_told_apart() {
        let (_dir, home) = home();
        let file = home.join("notes.txt");
        fs::write(&file, "Keep").unwrap();
        for parent in [file.clone(), file.join("inside")] {
            assert_eq!(
                NewFolderParent::check(&parent, &home),
                Err(NewFolderError::NotAFolder(parent))
            );
        }
        let locked = home.join("Locked");
        fs::create_dir(&locked).unwrap();
        fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
        let link = home.join("Shelf");
        symlink(&locked, &link).unwrap();
        if fs::write(locked.join("probe"), "").is_err() {
            for parent in [locked.clone(), link] {
                assert_eq!(
                    NewFolderParent::check(&parent, &home),
                    Err(NewFolderError::NotWritable(parent))
                );
            }
            assert_eq!(
                NewFolderParent::check(&projects_dir(&locked), &locked),
                Err(NewFolderError::NotWritable(locked))
            );
        }
    }

    #[test]
    fn anything_already_at_the_destination_refuses_it() {
        let (_dir, home) = home();
        fs::create_dir(home.join("Empty")).unwrap();
        fs::write(home.join("file"), "Keep").unwrap();
        symlink(home.join("Gone"), home.join("Link")).unwrap();
        let parent = NewFolderParent::check(&home, &home).unwrap();
        for name in ["Empty", "file", "Link"] {
            assert_eq!(
                parent.vacant(OsStr::new(name)),
                Err(NewFolderError::Occupied(home.join(name)))
            );
        }
        assert_eq!(
            parent.vacant(OsStr::new(&"a".repeat(256))),
            Err(NewFolderError::LongName)
        );
    }
}
