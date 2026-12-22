use super::{CHANGED, Commit, DIRECTORY, DefinitionPath, INVALID_HOME, Oid, Repository, Result, history, refused};
use crowbar_fs::{FileTarget, ReadError, open_dir_beneath_nofollow, open_regular_beneath_nofollow};
use git2::{
    FileMode, Index, ObjectType, RepositoryInitOptions, RepositoryOpenFlags, RepositoryState, Signature, Time,
    build::TreeUpdateBuilder,
};
use rustix::fs::{Mode, OFlags, mkdirat, openat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

const MAIN: &str = "refs/heads/main";
const PRIVATE: Mode = Mode::from_raw_mode(0o700);
const DIRTY: &str = "This definition has local edits. Review its file and Git staging area before saving.";
const BUSY: &str = "Git is busy in the Agent's home. Let it finish and try again.";
const MAX_INDEX: u64 = 8 * 1024 * 1024;
const MAX_ROLLBACK_BYTES: u64 = 1024 * 1024;

pub(super) fn open(home: &Path, create: bool) -> Result<Option<Repository>> {
    let relative = home.strip_prefix("/").map_err(|_| refused(INVALID_HOME))?;
    let root = home.join(DIRECTORY);
    let created = if create {
        let base = open_dir_beneath_nofollow(Path::new("/"), relative)?;
        match mkdirat(&base, DIRECTORY, PRIVATE) {
            Ok(()) => true,
            Err(Errno::EXIST) => false,
            Err(error) => return Err(io::Error::from(error).into()),
        }
    } else {
        false
    };
    let directory = match open_dir_beneath_nofollow(Path::new("/"), &relative.join(DIRECTORY)) {
        Ok(dir) => dir,
        Err(error) if !create && error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err(refused(INVALID_HOME)),
    };
    let meta = directory.metadata()?;
    if meta.mode() & 0o077 != 0 || meta.uid() != crate::sys::current_uid() {
        return Err(refused(
            "Keep ~/.crowbar-agent private. Only your account should have access.",
        ));
    }
    if created {
        let mut options = RepositoryInitOptions::new();
        options.initial_head("main")?.external_template(false).no_reinit(true);
        let repo = Repository::init_opts(&root, &options)?;
        return Ok(Some(repo));
    }
    check_git(&root)?;
    let repo = Repository::open_ext(&root, RepositoryOpenFlags::NO_SEARCH, &[] as &[&OsStr])?;
    if repo.workdir() != Some(root.as_path())
        || repo.path() != root.join(".git")
        || repo.state() != RepositoryState::Clean
        || repo.find_reference("HEAD")?.symbolic_target()? != Some(MAIN)
    {
        return Err(refused(INVALID_HOME));
    }
    Ok(Some(repo))
}

fn check_git(root: &Path) -> Result<()> {
    let git = root.join(".git");
    for directory in ["objects", "refs/heads"] {
        open_dir_beneath_nofollow(&git, Path::new(directory)).map_err(|_| refused(INVALID_HOME))?;
    }
    for path in ["commondir", "objects/info/alternates", "objects/info/http-alternates"] {
        if !matches!(fs::symlink_metadata(git.join(path)), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(refused(INVALID_HOME));
        }
    }
    for path in [
        "HEAD",
        "config",
        MAIN,
        "packed-refs",
        "logs/HEAD",
        "logs/refs/heads/main",
    ] {
        match open_regular_beneath_nofollow(&git, Path::new(path), Some(MAX_INDEX)) {
            Ok((_, meta)) if meta.nlink() == 1 => {}
            Err(ReadError::NotFound(_)) => {}
            _ => return Err(refused(INVALID_HOME)),
        }
    }
    for entry in fs::read_dir(git.join("objects"))? {
        if entry?.file_type()?.is_symlink() {
            return Err(refused(INVALID_HOME));
        }
    }
    Ok(())
}

struct LockedIndex {
    lock: PathBuf,
    published: bool,
}

impl Drop for LockedIndex {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.lock);
        }
    }
}

impl LockedIndex {
    fn acquire(repo: &Repository, path: &Path, current: Option<Oid>, unborn: bool) -> Result<(Self, Index)> {
        let lock = repo.path().join("index.lock");
        if !matches!(fs::symlink_metadata(&lock), Err(e) if e.kind() == io::ErrorKind::NotFound) {
            return Err(refused(BUSY));
        }
        let mut index = Index::open(&lock).map_err(|_| refused(BUSY))?;
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&lock)
            .map_err(|_| refused(BUSY))?;
        let guard = Self { lock, published: false };
        let index_time = match open_regular_beneath_nofollow(repo.path(), Path::new("index"), Some(MAX_INDEX)) {
            Ok((source, meta)) => {
                if meta.nlink() != 1 || io::copy(&mut source.take(MAX_INDEX + 1), &mut file)? != meta.len() {
                    return Err(refused(INVALID_HOME));
                }
                drop(file);
                index.read(true)?;
                meta.mtime()
            }
            Err(ReadError::NotFound(_)) if unborn => {
                index.clear()?;
                0
            }
            _ => return Err(refused(INVALID_HOME)),
        };
        let staged = index.get_path(path, 0);
        if index.has_conflicts()
            || staged.as_ref().map(|item| item.id) != current
            || staged.is_some_and(|item| item.mode != 0o100644 || item.flags_extended != 0)
            || index.iter().any(|item| {
                let other = Path::new(OsStr::from_bytes(&item.path));
                other != path && (other.starts_with(path) || path.starts_with(other))
            })
        {
            return Err(refused(DIRTY));
        }
        let racy_entries: Vec<_> = index
            .iter()
            .filter(|entry| {
                entry.mode != 0o160000 && entry.file_size != 0 && i64::from(entry.mtime.seconds()) >= index_time
            })
            .collect();
        for mut entry in racy_entries {
            entry.file_size = 0;
            index.add(&entry)?;
        }
        Ok((guard, index))
    }

    fn publish(mut self) -> Result<()> {
        fs::rename(&self.lock, self.lock.with_file_name("index"))
            .map_err(|_| refused("Git saved the definition but could not update its index. Check the staging area."))?;
        self.published = true;
        Ok(())
    }
}

fn target(root: &Path, path: &Path, current: Option<Oid>) -> Result<(FileTarget, Option<Vec<u8>>)> {
    let mut directory = open_dir_beneath_nofollow(root, Path::new(""))?;
    for part in path.parent().ok_or_else(|| refused(INVALID_HOME))? {
        if current.is_none()
            && let Err(error) = mkdirat(&directory, part, PRIVATE)
            && error != Errno::EXIST
        {
            return Err(io::Error::from(error).into());
        }
        directory = File::from(
            openat(
                &directory,
                part,
                OFlags::DIRECTORY | OFlags::NOFOLLOW | OFlags::CLOEXEC,
                Mode::empty(),
            )
            .map_err(|_| refused(DIRTY))?,
        );
    }
    let full = root.join(path);
    let dest = FileTarget::inspect(&full).map_err(|_| refused(DIRTY))?;
    if dest.exists() != current.is_some() || dest.path() != full {
        return Err(refused(DIRTY));
    }
    let Some(id) = current else {
        return Ok((dest, None));
    };
    let (file, meta) =
        open_regular_beneath_nofollow(root, path, Some(MAX_ROLLBACK_BYTES)).map_err(|error| match error {
            ReadError::TooLarge { .. } => refused(
                "This file exceeds 1 MiB. Review it in Git and commit a definition of up to 64 KiB before saving.",
            ),
            _ => refused(DIRTY),
        })?;
    let mut contents = Vec::new();
    file.take(MAX_ROLLBACK_BYTES + 1).read_to_end(&mut contents)?;
    if contents.len() as u64 != meta.len()
        || meta.nlink() != 1
        || meta.mode() & 0o111 != 0
        || Oid::hash_object(ObjectType::Blob, &contents)? != id
    {
        return Err(refused(DIRTY));
    }
    Ok((dest, Some(contents)))
}

fn replace(dest: &FileTarget, text: Option<&[u8]>) -> Result<FileTarget> {
    if let Some(bytes) = text {
        return Ok(dest.write(bytes)?);
    }
    dest.verify().map_err(|_| refused(DIRTY))?;
    fs::remove_file(dest.path())?;
    let removed = FileTarget::inspect(dest.path())?;
    if removed.exists() || removed.path() != dest.path() {
        return Err(refused(DIRTY));
    }
    Ok(removed)
}

pub(super) fn save(
    repo: &Repository,
    head: Option<&Commit<'_>>,
    key: &DefinitionPath,
    current: Option<Oid>,
    text: Option<&str>,
) -> Result<Oid> {
    let relative = PathBuf::from(key.to_string());
    let mut transaction = repo.transaction()?;
    transaction.lock_ref("HEAD").map_err(|_| refused(BUSY))?;
    transaction.lock_ref(MAIN).map_err(|_| refused(BUSY))?;
    if repo.find_reference("HEAD")?.symbolic_target()? != Some(MAIN)
        || history::head(repo)?.as_ref().map(Commit::id) != head.map(Commit::id)
    {
        return Err(refused(CHANGED));
    }
    let (lock, mut index) = LockedIndex::acquire(repo, &relative, current, head.is_none())?;
    let (dest, original) = target(repo.workdir().ok_or_else(|| refused(INVALID_HOME))?, &relative, current)?;
    let baseline = match head {
        Some(parent) => parent.tree()?,
        None => repo.find_tree(repo.treebuilder(None)?.write()?)?,
    };
    let mut update = TreeUpdateBuilder::new();
    let action = if let Some(text) = text {
        let id = repo.blob(text.as_bytes())?;
        if current == Some(id) {
            return head.map(Commit::id).ok_or_else(|| refused(INVALID_HOME));
        }
        update.upsert(&relative, id, FileMode::Blob)?;
        "Save"
    } else {
        update.remove(&relative)?;
        "Remove"
    };
    let tree = repo.find_tree(update.create_updated(repo, &baseline)?)?;
    if text.is_some() {
        let mut saved = Index::new()?;
        saved.read_tree(&tree)?;
        index.add(&saved.get_path(&relative, 0).ok_or_else(|| refused(INVALID_HOME))?)?;
    } else {
        index.remove(&relative, 0)?;
    }
    index.write()?;
    let seconds = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs();
    let author = Signature::new("Lever", "lever@example.org", &Time::new(seconds as i64, 0))?;
    let message = format!("{action} {key}");
    let id = repo.commit(None, &author, &author, &message, &tree, head.as_slice())?;
    transaction.set_target(MAIN, id, Some(&author), &message)?;
    let updated = replace(&dest, text.map(str::as_bytes))?;
    if transaction.commit().is_err() {
        let tip = history::head(repo)?.as_ref().map(Commit::id);
        if tip == head.map(Commit::id) && replace(&updated, original.as_deref()).is_ok() {
            return Err(refused(
                "Git could not save the definition. Check the repository in ~/.crowbar-agent.",
            ));
        }
        if tip != Some(id) {
            return Err(refused(
                "The file changed but Git could not record it. Check the Agent's home before retrying.",
            ));
        }
    }
    lock.publish()?;
    Ok(id)
}
