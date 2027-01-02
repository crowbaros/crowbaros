// SPDX-License-Identifier: MIT
//! XDG configuration paths and atomic file persistence with `fsync` and private modes.

use std::{
    env,
    fs::{self, DirBuilder, File, OpenOptions},
    io::{self, Write},
    os::unix::fs::{DirBuilderExt, OpenOptionsExt},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
    time::{SystemTime, UNIX_EPOCH},
};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Options controlling [`write_atomic`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WriteOptions {
    /// Mode passed to `DirBuilder` when creating missing parent directories.
    pub dir_mode: u32,
    /// Mode passed to `OpenOptions` when creating the temporary file.
    pub file_mode: u32,
    /// Whether to `fsync` the parent directory after renaming (best-effort; errors ignored).
    pub sync_dir: bool,
    /// Whether to refuse writing if any existing ancestor of the parent directory is a symlink.
    pub refuse_symlink_ancestors: bool,
}

impl Default for WriteOptions {
    fn default() -> Self {
        Self::private()
    }
}

impl WriteOptions {
    /// Private user configuration file (`0o700` directory, `0o600` file, `fsync` file & dir).
    pub const fn private() -> Self {
        Self {
            dir_mode: 0o700,
            file_mode: 0o600,
            sync_dir: true,
            refuse_symlink_ancestors: false,
        }
    }

    /// Standard shared user config file (e.g. `mimeapps.list` with `0o644` mode).
    pub const fn with_file_mode(mut self, file_mode: u32) -> Self {
        self.file_mode = file_mode;
        self
    }

    /// Require no symlink ancestors on the destination directory path.
    pub const fn with_refuse_symlink_ancestors(mut self, refuse: bool) -> Self {
        self.refuse_symlink_ancestors = refuse;
        self
    }
}

/// Resolve the person's XDG configuration directory: `$XDG_CONFIG_HOME` if set and absolute,
/// otherwise `$HOME/.config` if `$HOME` is set and absolute.
pub fn xdg_config_dir() -> io::Result<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| {
            env::var_os("HOME")
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .map(|h| h.join(".config"))
        })
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Cannot determine configuration directory (HOME/XDG_CONFIG_HOME unset).",
            )
        })
}

/// Resolve `$XDG_STATE_HOME/crowbaros`, or `$HOME/.local/state/crowbaros`
/// when `$XDG_STATE_HOME` is unset or relative.
pub fn crowbar_state_dir() -> io::Result<PathBuf> {
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_STATE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".local/state")))
        .map(|state| state.join("crowbaros"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Cannot determine state directory (HOME/XDG_STATE_HOME unset).",
            )
        })
}

/// Resolve `$XDG_CACHE_HOME/crowbaros`, or `$HOME/.cache/crowbaros` when
/// `$XDG_CACHE_HOME` is unset or relative.
pub fn crowbar_cache_dir() -> io::Result<PathBuf> {
    let absolute = |name| env::var_os(name).map(PathBuf::from).filter(|p| p.is_absolute());
    absolute("XDG_CACHE_HOME")
        .or_else(|| absolute("HOME").map(|home| home.join(".cache")))
        .map(|cache| cache.join("crowbaros"))
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                "Cannot determine cache directory (HOME/XDG_CACHE_HOME unset).",
            )
        })
}

/// Resolve `<xdg_config_dir>/crowbaros`.
pub fn crowbar_config_dir() -> io::Result<PathBuf> {
    Ok(xdg_config_dir()?.join("crowbaros"))
}

/// The person's CrowbarOS settings folder, relative to their home directory.
pub const PERSON_CONFIG_DIR: &str = ".config/crowbaros";

/// The CrowbarOS settings folder of the person whose home directory is `home`:
/// `<home>/.config/crowbaros`. No environment variable is read.
pub fn person_config_dir(home: &Path) -> PathBuf {
    home.join(PERSON_CONFIG_DIR)
}

/// The CrowbarOS state folder of the person whose home directory is `home`:
/// `<home>/.local/state/crowbaros`. No environment variable is read.
pub fn person_state_dir(home: &Path) -> PathBuf {
    home.join(".local/state/crowbaros")
}

/// Resolve `<xdg_config_dir>/crowbaros/<filename>`.
pub fn crowbar_config_path(filename: &str) -> io::Result<PathBuf> {
    Ok(crowbar_config_dir()?.join(filename))
}

/// Refuse if any existing ancestor of `path` is a symbolic link.
pub fn refuse_symlink_ancestors(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        if fs::symlink_metadata(ancestor).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Path '{}' must not traverse a symbolic link.", path.display()),
            ));
        }
    }
    Ok(())
}

/// Recursively create `dir` with the requested Unix mode for newly created directories.
pub fn ensure_dir(dir: &Path, mode: u32) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(mode).create(dir)
}

fn resolved_parent(path: &Path) -> io::Result<&Path> {
    let parent = path.parent().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Path '{}' has no parent directory.", path.display()),
        )
    })?;
    if parent.as_os_str().is_empty() {
        Ok(Path::new("."))
    } else {
        Ok(parent)
    }
}

/// Best-effort `fsync` of the parent directory containing `path`.
pub fn sync_parent_dir(path: &Path) -> io::Result<()> {
    let parent = resolved_parent(path)?;
    File::open(parent)?.sync_all()
}

/// Create a uniquely named temporary file in `dir` using `O_CREAT | O_EXCL` with `file_mode`.
///
/// The returned path is hidden (`.<prefix>.<pid>.<nanos>.<seq>.tmp`) and guaranteed not to
/// collide with or overwrite an existing file or symlink.
pub fn create_private_temp(dir: &Path, prefix: &str, file_mode: u32) -> io::Result<(PathBuf, File)> {
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    for _ in 0..16 {
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let temp_path = dir.join(format!(".{prefix}.{pid}.{stamp}.{seq}.tmp"));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(file_mode)
            .open(&temp_path)
        {
            Ok(file) => return Ok((temp_path, file)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!("Failed to allocate unique temporary file in '{}'.", dir.display()),
    ))
}

/// Atomically write `data` to `path` with `0o700` parent dirs, `0o600` temp file, `fsync`,
/// atomic rename, and best-effort parent directory `fsync`.
pub fn write_private_atomic(path: &Path, data: &[u8]) -> io::Result<()> {
    write_atomic(path, data, WriteOptions::private())
}

/// Sync a private file, then publish it only if the destination still matches.
/// `None` requires a new name and never replaces an entry. For `Some`, the
/// byte comparison and the rename are separate operations. The comparison
/// follows links and the rename replaces the entry at `path`. A mismatch
/// returns [`io::ErrorKind::AlreadyExists`].
pub fn write_private_atomic_if_unchanged(path: &Path, data: &[u8], expected: Option<&[u8]>) -> io::Result<()> {
    write_atomic_inner(path, data, WriteOptions::private(), None, |temp, _| {
        publish_if_unchanged(temp, path, expected)
    })
}

fn publish_if_unchanged(temp: &Path, path: &Path, expected: Option<&[u8]>) -> io::Result<()> {
    let Some(expected) = expected else {
        return crate::placement::rename_noreplace(temp, path);
    };
    match crate::read_regular_bounded(path, expected.len() as u64) {
        Ok(bytes) if bytes == expected => fs::rename(temp, path),
        Err(crate::ReadError::PermissionDenied(e) | crate::ReadError::Io(e)) => Err(e),
        _ => Err(io::Error::new(io::ErrorKind::AlreadyExists, "The destination changed.")),
    }
}

/// Atomically write `data` to `path` using the supplied [`WriteOptions`].
///
/// Always cleans up the temporary file if writing, syncing, or renaming fails.
pub fn write_atomic(path: &Path, data: &[u8], options: WriteOptions) -> io::Result<()> {
    write_atomic_inner(path, data, options, None, |temp, _| fs::rename(temp, path))
}

/// Atomically write `data` to `path`, preserving existing regular-file permissions.
///
/// When `path` already exists, it must be a regular file (never a symlink, directory, or special
/// file) and its permissions are preserved on the replacement file. When `path` does not exist,
/// `options.file_mode` is applied via [`write_atomic`].
pub fn write_atomic_preserving_mode(path: &Path, data: &[u8], options: WriteOptions) -> io::Result<()> {
    let permissions = match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_file() => Some(meta.permissions()),
        Ok(_) => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("Target '{}' is not a regular file.", path.display()),
            ));
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => None,
        Err(err) => return Err(err),
    };
    write_atomic_inner(path, data, options, permissions, |temp, _| fs::rename(temp, path))
}

fn write_atomic_inner(
    path: &Path,
    data: &[u8],
    options: WriteOptions,
    permissions: Option<fs::Permissions>,
    publish: impl FnOnce(&Path, &File) -> io::Result<()>,
) -> io::Result<()> {
    let parent = resolved_parent(path)?;
    if options.refuse_symlink_ancestors {
        refuse_symlink_ancestors(parent)?;
    }
    ensure_dir(parent, options.dir_mode)?;

    let prefix = path
        .file_name()
        .and_then(|s| s.to_str())
        .filter(|name| name.len() <= 128)
        .unwrap_or("file");
    staged_write(path, data, options, permissions, prefix, publish)
}

pub(crate) fn staged_write<T>(
    path: &Path,
    data: &[u8],
    options: WriteOptions,
    permissions: Option<fs::Permissions>,
    prefix: &str,
    publish: impl FnOnce(&Path, &File) -> io::Result<T>,
) -> io::Result<T> {
    let (temp_path, mut file) = create_private_temp(resolved_parent(path)?, prefix, options.file_mode)?;
    let res = (|| {
        file.write_all(data)?;
        if let Some(perms) = permissions {
            file.set_permissions(perms)?;
        }
        file.sync_all()?;
        let result = publish(&temp_path, &file)?;
        if options.sync_dir {
            let _ = sync_parent_dir(path);
        }
        Ok(result)
    })();

    if res.is_err() {
        let _ = fs::remove_file(&temp_path);
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    fn temp_root(label: &str) -> PathBuf {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let dir = env::temp_dir().join(format!(
            "crowbar-fs-config-{label}-{}-{stamp}-{seq}",
            std::process::id()
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_persons_settings_folder_is_dot_config_crowbaros_in_the_home_it_is_given() {
        assert_eq!(PERSON_CONFIG_DIR, ".config/crowbaros");
        for (home, folder) in [
            ("/home/alex", "/home/alex/.config/crowbaros"),
            ("/home/alex/", "/home/alex/.config/crowbaros"),
            ("/", "/.config/crowbaros"),
            ("relative/home", "relative/home/.config/crowbaros"),
            ("", ".config/crowbaros"),
        ] {
            assert_eq!(person_config_dir(Path::new(home)).as_os_str(), folder, "{home:?}");
        }
    }

    #[test]
    fn chosen_destinations_require_the_same_file_and_folder() {
        use crate::FileTarget;
        let root = temp_root("file-target");
        let folder = root.join("documents");
        fs::create_dir(&folder).unwrap();
        let path = folder.join("two words.txt");
        let empty = FileTarget::inspect(&path).unwrap();
        assert!(!empty.exists());
        let first = empty.write(b"first").unwrap();
        assert!(first.exists() && empty.write(b"later").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"first");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let second = first.write(b"second").unwrap();
        assert!(first.write(b"again").is_err());
        fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
        assert!(second.write(b"stale").is_err());
        let selected = FileTarget::inspect(&path).unwrap().write(b"ok").unwrap();
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o640);
        fs::write(&path, b"edited").unwrap();
        assert!(selected.write(b"draft").is_err());
        assert_eq!(fs::read(&path).unwrap(), b"edited");
        let before_delete = FileTarget::inspect(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(before_delete.write(b"revived").is_err());
        let before_move = FileTarget::inspect(&path).unwrap();
        fs::rename(&folder, root.join("moved")).unwrap();
        assert!(before_move.write(b"misplaced").is_err() && !folder.exists());
        fs::create_dir(&folder).unwrap();
        assert!(before_move.write(b"misplaced").is_err());
        assert_eq!(fs::read_dir(&folder).unwrap().count(), 0);
        symlink(root.join("other"), &path).unwrap();
        assert!(FileTarget::inspect(&path).is_err());
        assert!(FileTarget::inspect(&folder).is_err());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_private_save_keeps_an_edit_creation_or_deletion_during_staging() {
        let original = Some(b"left".as_slice());
        let edit = Some(b"next".as_slice());
        for (expected, intervening) in [(original, edit), (None, edit), (original, None)] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("state");
            if let Some(bytes) = expected {
                fs::write(&path, bytes).unwrap();
            }
            let result = write_atomic_inner(&path, b"mine", WriteOptions::private(), None, |temp, _| {
                assert_eq!(fs::read(temp)?, b"mine");
                match intervening {
                    Some(bytes) => fs::write(&path, bytes)?,
                    None => fs::remove_file(&path)?,
                }
                publish_if_unchanged(temp, &path, expected)
            });
            assert_eq!(result.unwrap_err().kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&path).ok().as_deref(), intervening);
            assert_eq!(
                fs::read_dir(dir.path()).unwrap().count(),
                usize::from(intervening.is_some())
            );
        }
    }

    #[test]
    fn a_private_save_checks_the_original_bytes_and_never_inherits_shared_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let parent = dir.path().join("private");
        let path = parent.join("state");
        write_private_atomic_if_unchanged(&path, b"first", None).unwrap();
        assert_eq!(fs::metadata(&parent).unwrap().permissions().mode() & 0o777, 0o700);
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        for stale in [None, Some(b"".as_slice()), Some(b"other"), Some(b"longer")] {
            let err = write_private_atomic_if_unchanged(&path, b"lost", stale).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&path).unwrap(), b"first");
        }
        write_private_atomic_if_unchanged(&path, b"saved", Some(b"first")).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"saved");
        assert_eq!(fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        let link = parent.join("link");
        symlink("missing", &link).unwrap();
        assert!(write_private_atomic_if_unchanged(&link, b"lost", None).is_err());
        assert!(link.is_symlink());
        assert_eq!(fs::read_dir(&parent).unwrap().count(), 2);
    }

    #[test]
    fn write_private_atomic_sets_modes_replaces_content_and_leaves_no_temps() {
        let root = temp_root("atomic");
        let nested = root.join("private/crowbaros");
        let target = nested.join("state.json");

        write_private_atomic(&target, b"{\"v\":1}\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":1}\n");
        let file_mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(file_mode, 0o600);
        let dir_mode = fs::metadata(&nested).unwrap().permissions().mode() & 0o777;
        assert_eq!(dir_mode, 0o700);

        write_private_atomic(&target, b"{\"v\":2}\n").unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"{\"v\":2}\n");
        let entries: Vec<_> = fs::read_dir(&nested)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(entries, vec!["state.json"]);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn atomic_writes_keep_the_full_destination_name_at_the_filesystem_limit() {
        let root = temp_root("long-name");
        let target = root.join("海".repeat(85));
        assert_eq!(target.file_name().unwrap().len(), 255);
        write_private_atomic(&target, b"first").unwrap();
        write_atomic_preserving_mode(&target, b"second", WriteOptions::private()).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"second");
        assert_eq!(fs::read_dir(&root).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn write_atomic_respects_custom_mode_and_refuses_symlink_ancestors() {
        let root = temp_root("symlink");
        let real_dir = root.join("real");
        fs::create_dir_all(&real_dir).unwrap();
        let link_dir = root.join("link");
        symlink(&real_dir, &link_dir).unwrap();

        let err = write_atomic(
            &link_dir.join("theme.json"),
            b"{}\n",
            WriteOptions::private().with_refuse_symlink_ancestors(true),
        )
        .unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert!(!real_dir.join("theme.json").exists());

        let pub_file = real_dir.join("mimeapps.list");
        write_atomic(
            &pub_file,
            b"[Default Applications]\n",
            WriteOptions::private().with_file_mode(0o644),
        )
        .unwrap();
        let mode = fs::metadata(&pub_file).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode & 0o600, 0o600);
        assert_eq!(mode & 0o111, 0);

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn resolved_parent_treats_bare_relative_filename_as_current_dir() {
        assert_eq!(resolved_parent(Path::new("state.json")).unwrap(), Path::new("."));
        assert!(sync_parent_dir(Path::new("state.json")).is_ok());
    }

    #[test]
    fn write_atomic_preserving_mode_keeps_existing_mode_and_refuses_non_regular() {
        let root = temp_root("preserve-mode");
        let target = root.join("script.sh");
        fs::write(&target, b"old\n").unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o750)).unwrap();

        write_atomic_preserving_mode(&target, b"new\n", WriteOptions::private().with_file_mode(0o600)).unwrap();
        assert_eq!(fs::read(&target).unwrap(), b"new\n");
        let mode = fs::metadata(&target).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o750);

        let link = root.join("link.sh");
        symlink(&target, &link).unwrap();
        let err = write_atomic_preserving_mode(&link, b"x", WriteOptions::private()).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        assert_eq!(fs::read(&target).unwrap(), b"new\n");

        let dir_err = write_atomic_preserving_mode(&root, b"x", WriteOptions::private()).unwrap_err();
        assert_eq!(dir_err.kind(), io::ErrorKind::InvalidInput);

        let _ = fs::remove_dir_all(&root);
    }
}
