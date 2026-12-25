//! Files in the person's home, reached from the home one folder at a time
//! with no symbolic link followed on the way. A folder the command writes
//! in or removes from, such as `~/.local/bin`, may be a link to storage
//! that other people or programs share; a file of the same name there is
//! not the app's, so a link in the way is refused, never followed.

use std::ffi::{CStr, CString, OsStr};
use std::io;
use std::os::fd::{AsRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use rustix::fs::{AtFlags, FileType, FlockOperation, Mode, OFlags};

const OPEN_HOME: OFlags = OFlags::RDONLY.union(OFlags::DIRECTORY).union(OFlags::CLOEXEC);
const OPEN_FOLDER: OFlags = OPEN_HOME.union(OFlags::NOFOLLOW);
const CREATE_FILE: OFlags = OFlags::WRONLY
    .union(OFlags::CREATE)
    .union(OFlags::EXCL)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const OPEN_TO_READ: OFlags = OFlags::RDONLY
    .union(OFlags::NONBLOCK)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
const OPEN_OR_CREATE_FILE: OFlags = OFlags::RDWR
    .union(OFlags::CREATE)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);

const MAX_JSON_BYTES: u64 = 1 << 20;

/// A folder beneath the home, open, reached with no link followed.
pub(crate) struct Dir {
    fd: OwnedFd,
    /// The folder's path, for messages.
    path: PathBuf,
}

/// What is at a name in a folder, without following a link there.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
pub(crate) enum Kind {
    File,
    Dir,
    Link,
    Other,
}

fn c_name(name: &OsStr) -> Result<CString, String> {
    CString::new(name.as_bytes()).map_err(|_| format!("{name:?} holds a NUL byte"))
}

fn plain_parts(relative: &Path) -> Result<Vec<&OsStr>, String> {
    relative
        .components()
        .map(|c| match c {
            Component::Normal(name) => Ok(name),
            _ => Err(format!("{} is not a plain path inside the home", relative.display())),
        })
        .collect()
}

fn open_dir_at(dir: &OwnedFd, name: &CStr) -> io::Result<OwnedFd> {
    Ok(rustix::fs::openat(dir, name, OPEN_FOLDER, Mode::empty())?)
}

/// The folder `relative` names beneath `home`, each part opened with no
/// link followed. With `create`, missing folders are made. None when one
/// is missing and `create` is not given.
pub(crate) fn dir(home: &Path, relative: &Path, create: bool) -> Result<Option<Dir>, String> {
    let home_c = c_name(home.as_os_str())?;
    // The home itself may be reached through a link, as /home sometimes is.
    let fd = rustix::fs::openat(rustix::fs::CWD, home_c.as_c_str(), OPEN_HOME, Mode::empty())
        .map_err(|e| format!("cannot open {}: {}", home.display(), io::Error::from(e)))?;
    let mut current = Dir {
        fd,
        path: home.to_path_buf(),
    };
    for part in plain_parts(relative)? {
        let name = c_name(part)?;
        let path = current.path.join(part);
        let opened = match open_dir_at(&current.fd, &name) {
            Err(e) if e.kind() == io::ErrorKind::NotFound && create => {
                match rustix::fs::mkdirat(&current.fd, name.as_c_str(), Mode::from_bits_retain(0o755))
                    .map_err(io::Error::from)
                {
                    Ok(()) => open_dir_at(&current.fd, &name),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => open_dir_at(&current.fd, &name),
                    Err(e) => Err(e),
                }
            }
            other => other,
        };
        match opened {
            Ok(fd) => current = Dir { fd, path },
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(_) if current.kind(part) == Some(Kind::Link) => {
                return Err(format!(
                    "{} is a symbolic link: crowbar vendor-apps follows no link on its way through your home, \
                     so nothing beneath it is written or removed",
                    path.display()
                ));
            }
            Err(e) => return Err(format!("cannot open the folder {}: {e}", path.display())),
        }
    }
    Ok(Some(current))
}

pub(crate) fn ensure_dir(home: &Path, relative: &Path) -> Result<Dir, String> {
    dir(home, relative, true)?.ok_or_else(|| format!("cannot open the folder {}", home.join(relative).display()))
}

impl Dir {
    /// What is at `name` here, not following a link; None when nothing is.
    pub(crate) fn kind(&self, name: &OsStr) -> Option<Kind> {
        let name = c_name(name).ok()?;
        let stat = rustix::fs::statat(&self.fd, name.as_c_str(), AtFlags::SYMLINK_NOFOLLOW).ok()?;
        Some(match FileType::from_raw_mode(stat.st_mode) {
            FileType::RegularFile => Kind::File,
            FileType::Directory => Kind::Dir,
            FileType::Symlink => Kind::Link,
            _ => Kind::Other,
        })
    }

    /// Where the link at `name` points, or None when it is not a link.
    pub(crate) fn read_link(&self, name: &OsStr) -> Option<PathBuf> {
        let name = c_name(name).ok()?;
        let mut buffer = vec![0u8; libc::PATH_MAX as usize];
        let n = rustix::fs::readlinkat_raw(&self.fd, name.as_c_str(), buffer.as_mut_slice()).ok()?;
        buffer.truncate(n);
        Some(PathBuf::from(OsStr::from_bytes(&buffer)))
    }

    /// Removes the file or link at `name`, never a folder. False when
    /// nothing was there.
    pub(crate) fn remove_file(&self, name: &OsStr) -> Result<bool, String> {
        match self.kind(name) {
            None => return Ok(false),
            Some(Kind::Dir) => return Err(format!("{} is a folder", self.path.join(name).display())),
            Some(_) => {}
        }
        let c = c_name(name)?;
        rustix::fs::unlinkat(&self.fd, c.as_c_str(), AtFlags::empty()).map_err(|e| {
            format!(
                "cannot remove {}: {}",
                self.path.join(name).display(),
                io::Error::from(e)
            )
        })?;
        Ok(true)
    }

    /// Removes what is at `name`, a folder with all it holds, or a file or
    /// a link, itself and not what it points at. False when nothing was there.
    pub(crate) fn remove_all(&self, name: &OsStr) -> Result<bool, String> {
        match self.kind(name) {
            None => Ok(false),
            Some(Kind::Dir) => {
                // Naming via self's open dir fd avoids re-traversing parent paths; remove_dir_all never follows symlinks.
                std::fs::remove_dir_all(self.through(name))
                    .map_err(|e| format!("cannot remove {}: {e}", self.path.join(name).display()))?;
                Ok(true)
            }
            Some(_) => self.remove_file(name),
        }
    }

    pub(crate) fn through(&self, name: &OsStr) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.fd.as_raw_fd())).join(name)
    }

    /// Writes `bytes` at `name` in one step, in place of a file there, with
    /// this mode.
    pub(crate) fn write(&self, name: &OsStr, bytes: &[u8], mode: u32) -> Result<(), String> {
        use std::io::Write;
        let shown = self.path.join(name);
        let temporary = c_name(&temporary_name(name))?;
        let _ = rustix::fs::unlinkat(&self.fd, temporary.as_c_str(), AtFlags::empty());
        let fd = rustix::fs::openat(
            &self.fd,
            temporary.as_c_str(),
            CREATE_FILE,
            Mode::from_bits_retain(mode),
        )
        .map_err(|e| format!("cannot write {}: {}", shown.display(), io::Error::from(e)))?;
        let mut file = std::fs::File::from(fd);
        let written = file.write_all(bytes).and_then(|()| file.sync_all());
        drop(file);
        written
            .and_then(|()| self.rename_temporary(&temporary, name))
            .map_err(|e| {
                let _ = rustix::fs::unlinkat(&self.fd, temporary.as_c_str(), AtFlags::empty());
                format!("cannot write {}: {e}", shown.display())
            })
    }

    /// Makes `name` a link to `target` in one step, in place of what is there.
    pub(crate) fn symlink(&self, name: &OsStr, target: &Path) -> Result<(), String> {
        let shown = self.path.join(name);
        let temporary = c_name(&temporary_name(name))?;
        let target = c_name(target.as_os_str())?;
        let _ = rustix::fs::unlinkat(&self.fd, temporary.as_c_str(), AtFlags::empty());
        rustix::fs::symlinkat(target.as_c_str(), &self.fd, temporary.as_c_str())
            .map_err(io::Error::from)
            .and_then(|()| self.rename_temporary(&temporary, name))
            .map_err(|e| {
                let _ = rustix::fs::unlinkat(&self.fd, temporary.as_c_str(), AtFlags::empty());
                format!("cannot link {}: {e}", shown.display())
            })
    }

    /// Creates a symbolic link `name -> target` directly in this folder,
    /// replacing any non-folder at `name`, without touching any temporary
    /// sibling name. Used when unpacking archives into staging.
    pub(crate) fn create_symlink(&self, name: &OsStr, target: &Path) -> Result<(), String> {
        let shown = self.path.join(name);
        self.remove_file(name)?;
        let name_c = c_name(name)?;
        let target_c = c_name(target.as_os_str())?;
        rustix::fs::symlinkat(target_c.as_c_str(), &self.fd, name_c.as_c_str())
            .map_err(|e| format!("cannot link {}: {}", shown.display(), io::Error::from(e)))
    }

    /// Creates a new regular file `name` here, replacing any non-folder
    /// already there, never following a link, with owner read/write so the
    /// caller can write its contents before setting its final mode.
    pub(crate) fn create_file(&self, name: &OsStr) -> Result<std::fs::File, String> {
        let shown = self.path.join(name);
        self.remove_file(name)?;
        let c = c_name(name)?;
        rustix::fs::openat(&self.fd, c.as_c_str(), CREATE_FILE, Mode::from_bits_retain(0o600))
            .map(std::fs::File::from)
            .map_err(|e| format!("cannot create {}: {}", shown.display(), io::Error::from(e)))
    }

    /// Sets `file`'s mode via `fchmod(2)`, stripping special and group/other
    /// write bits.
    pub(crate) fn finish_file_mode(file: &std::fs::File, mode: u32, shown: &str) -> Result<(), String> {
        let safe_mode = mode & 0o755;
        rustix::fs::fchmod(file, Mode::from_bits_retain(safe_mode))
            .map_err(|e| format!("cannot set the mode of {shown}: {}", io::Error::from(e)))
    }

    /// Makes `name` a hard link to the regular file `target_name` in
    /// `target_dir`, replacing any non-folder already at `name`, never
    /// following a link on either side.
    pub(crate) fn hard_link(&self, name: &OsStr, target_dir: &Dir, target_name: &OsStr) -> Result<(), String> {
        let shown = self.path.join(name);
        if target_dir.kind(target_name) != Some(Kind::File) {
            return Err(format!(
                "{} cannot be hard-linked: {} is not a regular file",
                shown.display(),
                target_dir.path.join(target_name).display()
            ));
        }
        if name == target_name && self.same_dir(target_dir) {
            return Ok(());
        }
        self.remove_file(name)?;
        let (target_c, name_c) = (c_name(target_name)?, c_name(name)?);
        rustix::fs::linkat(
            &target_dir.fd,
            target_c.as_c_str(),
            &self.fd,
            name_c.as_c_str(),
            AtFlags::empty(),
        )
        .map_err(|e| format!("cannot hard-link {}: {}", shown.display(), io::Error::from(e)))
    }

    fn same_dir(&self, other: &Dir) -> bool {
        let a = rustix::fs::fstat(&self.fd);
        let b = rustix::fs::fstat(&other.fd);
        matches!((a, b), (Ok(a), Ok(b)) if a.st_dev == b.st_dev && a.st_ino == b.st_ino)
    }

    /// The names of entries directly inside this open folder, read through
    /// its own descriptor so nothing above it is followed again.
    pub(crate) fn entry_names(&self) -> Result<Vec<String>, String> {
        let through = PathBuf::from(format!("/proc/self/fd/{}", self.fd.as_raw_fd()));
        let entries =
            std::fs::read_dir(&through).map_err(|e| format!("cannot read the folder {}: {e}", self.path.display()))?;
        let mut names = Vec::new();
        for entry in entries.flatten() {
            if let Ok(name) = entry.file_name().into_string() {
                names.push(name);
            }
        }
        names.sort();
        Ok(names)
    }

    /// Sets this folder's mode, on the folder opened, never through a path.
    pub(crate) fn set_mode(&self, mode: u32) -> Result<(), String> {
        rustix::fs::fchmod(&self.fd, Mode::from_bits_retain(mode))
            .map_err(|e| format!("cannot set the mode of {}: {}", self.path.display(), io::Error::from(e)))
    }

    /// Renames `from` to `to` in this folder, in one step, in place of
    /// what is at `to`.
    pub(crate) fn rename(&self, from: &OsStr, to: &OsStr) -> Result<(), String> {
        let (from_c, to_c) = (c_name(from)?, c_name(to)?);
        rustix::fs::renameat(&self.fd, from_c.as_c_str(), &self.fd, to_c.as_c_str()).map_err(|e| {
            format!(
                "cannot move {} to {}: {}",
                self.path.join(from).display(),
                self.path.join(to).display(),
                io::Error::from(e)
            )
        })
    }

    pub(crate) fn hold(&self) -> Result<(), String> {
        rustix::fs::flock(&self.fd, FlockOperation::LockExclusive)
            .map_err(|e| format!("cannot hold {}: {}", self.path.display(), io::Error::from(e)))
    }

    pub(crate) fn open_to_read(&self, name: &OsStr) -> Result<Option<std::fs::File>, String> {
        let c = c_name(name)?;
        let file = match rustix::fs::openat(&self.fd, c.as_c_str(), OPEN_TO_READ, Mode::empty()) {
            Ok(fd) => std::fs::File::from(fd),
            Err(rustix::io::Errno::NOENT) => return Ok(None),
            Err(rustix::io::Errno::LOOP) => return Err("it is a symbolic link".into()),
            Err(e) => return Err(io::Error::from(e).to_string()),
        };
        match file.metadata() {
            Ok(metadata) if metadata.is_file() => Ok(Some(file)),
            _ => Err("it is not a regular file".into()),
        }
    }

    /// Opens the regular file `name` here for reading and writing, made if
    /// missing, never through a link, and never emptied.
    pub(crate) fn open_file(&self, name: &OsStr) -> Result<std::fs::File, String> {
        let shown = self.path.join(name);
        let c = c_name(name)?;
        let fd = rustix::fs::openat(
            &self.fd,
            c.as_c_str(),
            OPEN_OR_CREATE_FILE,
            Mode::from_bits_retain(0o644),
        )
        .map_err(|e| format!("cannot open {}: {}", shown.display(), io::Error::from(e)))?;
        let file = std::fs::File::from(fd);
        match file.metadata() {
            Ok(metadata) if metadata.is_file() => Ok(file),
            _ => Err(format!("{} is not a regular file", shown.display())),
        }
    }

    fn rename_temporary(&self, temporary: &CStr, name: &OsStr) -> io::Result<()> {
        let name = CString::new(name.as_bytes()).map_err(io::Error::other)?;
        Ok(rustix::fs::renameat(&self.fd, temporary, &self.fd, name.as_c_str())?)
    }
}

pub(crate) fn read_json<T: serde::de::DeserializeOwned>(file: std::fs::File) -> Result<T, String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    file.take(MAX_JSON_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_JSON_BYTES {
        return Err("it is too large".into());
    }
    serde_json::from_slice(&bytes).map_err(|e| e.to_string())
}

fn temporary_name(name: &OsStr) -> std::ffi::OsString {
    let mut temporary = std::ffi::OsString::from(".");
    temporary.push(name);
    temporary.push(".crowbar-install");
    temporary
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    #[test]
    fn each_open_passes_the_flags_it_names_and_no_other() {
        let bits = |flags: libc::c_int| OFlags::from_bits_retain(flags as _);
        assert_eq!(OPEN_HOME, bits(libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC));
        assert_eq!(
            OPEN_FOLDER,
            bits(libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        );
        assert_eq!(
            CREATE_FILE,
            bits(libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        );
        assert_eq!(
            OPEN_TO_READ,
            bits(libc::O_RDONLY | libc::O_NONBLOCK | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        );
        assert_eq!(
            OPEN_OR_CREATE_FILE,
            bits(libc::O_RDWR | libc::O_CREAT | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        );
        assert_eq!(
            AtFlags::SYMLINK_NOFOLLOW,
            AtFlags::from_bits_retain(libc::AT_SYMLINK_NOFOLLOW as _)
        );
        assert_eq!(AtFlags::empty().bits(), 0);
        assert_eq!(Mode::from_bits_retain(0o4755).bits(), 0o4755);
    }

    #[test]
    fn a_folder_is_reached_and_made_with_no_link_followed() {
        let dir = TempDir::new().unwrap();
        let made = super::dir(dir.path(), Path::new(".local/bin"), true).unwrap().unwrap();
        assert_eq!(made.path, dir.path().join(".local/bin"));
        assert!(
            super::dir(dir.path(), Path::new(".local/missing"), false)
                .unwrap()
                .is_none()
        );
        made.write(OsStr::new("a"), b"x", 0o644).unwrap();
        assert_eq!(fs::read(dir.path().join(".local/bin/a")).unwrap(), b"x");
        made.symlink(OsStr::new("l"), Path::new("/nowhere")).unwrap();
        assert_eq!(made.kind(OsStr::new("l")), Some(Kind::Link));
        assert_eq!(made.read_link(OsStr::new("l")).unwrap(), Path::new("/nowhere"));
        assert!(made.remove_file(OsStr::new("l")).unwrap());
        assert!(!made.remove_file(OsStr::new("l")).unwrap());
    }

    #[test]
    fn a_symlinked_parent_is_refused_on_write_and_on_remove() {
        let dir = TempDir::new().unwrap();
        let shared = dir.path().join("shared");
        fs::create_dir_all(shared.join("apps")).unwrap();
        fs::write(shared.join("apps/t.desktop"), "someone else's").unwrap();
        fs::create_dir_all(dir.path().join("home/.local")).unwrap();
        std::os::unix::fs::symlink(&shared, dir.path().join("home/.local/share")).unwrap();
        let home = dir.path().join("home");
        for create in [false, true] {
            let error = super::dir(&home, Path::new(".local/share/apps"), create).err().unwrap();
            assert!(error.contains("is a symbolic link"), "{error}");
        }
        assert_eq!(
            fs::read_to_string(shared.join("apps/t.desktop")).unwrap(),
            "someone else's"
        );
    }

    #[test]
    fn removing_a_folder_takes_what_it_holds_and_a_link_only_itself() {
        let dir = TempDir::new().unwrap();
        let outside = dir.path().join("outside");
        fs::create_dir_all(&outside).unwrap();
        fs::write(outside.join("keep"), "kept").unwrap();
        let home = dir.path().join("home");
        fs::create_dir_all(home.join("a/b/c")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("a/b/to-outside")).unwrap();
        std::os::unix::fs::symlink(&outside, home.join("a/link")).unwrap();
        let a = super::dir(&home, Path::new("a"), false).unwrap().unwrap();
        assert!(a.remove_all(OsStr::new("link")).unwrap());
        assert!(a.remove_all(OsStr::new("b")).unwrap());
        assert!(!home.join("a/b").exists());
        assert_eq!(fs::read_to_string(outside.join("keep")).unwrap(), "kept");
        assert!(a.remove_file(OsStr::new("missing")).is_ok_and(|removed| !removed));
    }
}
