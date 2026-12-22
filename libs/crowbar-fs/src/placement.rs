// SPDX-License-Identifier: MIT

use std::{
    ffi::{OsStr, OsString},
    fs::{self, Metadata},
    io,
    os::unix::{
        ffi::{OsStrExt, OsStringExt},
        fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
};

/// The device and inode of what is at `path`, without following a link.
pub fn item_identity(path: &Path) -> Option<(u64, u64)> {
    identity(path).ok()
}

pub(super) fn file_name_of(path: &Path) -> Result<&OsStr, String> {
    path.file_name().ok_or_else(|| "This item has no name.".to_string())
}

fn is_cross_device(err: &io::Error) -> bool {
    err.raw_os_error() == Some(libc::EXDEV)
}

/// Renames `src` to `dst` and never replaces what is at `dst`, even if it appears after a check:
/// an existing target fails with `AlreadyExists`.
pub fn rename_noreplace(src: &Path, dst: &Path) -> io::Result<()> {
    match rustix::fs::renameat_with(
        rustix::fs::CWD,
        src,
        rustix::fs::CWD,
        dst,
        rustix::fs::RenameFlags::NOREPLACE,
    ) {
        Ok(()) => Ok(()),
        Err(err) if err == rustix::io::Errno::INVAL => rename_noreplace_fallback(src, dst),
        Err(err) => Err(io::Error::from(err)),
    }
}

fn rename_noreplace_fallback(src: &Path, dst: &Path) -> io::Result<()> {
    if !fs::symlink_metadata(src)?.is_dir() {
        match fs::hard_link(src, dst) {
            Ok(()) => {
                return fs::remove_file(src).inspect_err(|_| {
                    let _ = fs::remove_file(dst);
                });
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::from(io::ErrorKind::Unsupported))
}

/// The name to try on attempt `idx`: `name`, then `stem (copy).ext`, `stem (copy 2).ext`, …
/// A folder's name is never split at a dot.
fn candidate_name(name: &OsStr, idx: usize, is_folder: bool) -> OsString {
    if idx == 0 {
        return name.to_os_string();
    }
    let bytes = name.as_bytes();
    let split = match bytes.iter().rposition(|b| *b == b'.') {
        _ if is_folder => bytes.len(),
        Some(0) | None => bytes.len(),
        Some(dot) => dot,
    };
    let (stem, ext) = bytes.split_at(split);
    let mut out = stem.to_vec();
    if idx == 1 {
        out.extend_from_slice(b" (copy)");
    } else {
        out.extend_from_slice(format!(" (copy {idx})").as_bytes());
    }
    out.extend_from_slice(ext);
    OsString::from_vec(out)
}

/// Calls `place` with each free-looking name in `dir` until it succeeds. `place` must create its
/// target atomically and fail with `AlreadyExists` only when that name is taken, so nothing is ever
/// overwritten.
pub fn place_new(
    dir: &Path,
    name: &OsStr,
    is_folder: bool,
    mut place: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<PathBuf> {
    for idx in 0..10_000 {
        let target = dir.join(candidate_name(name, idx, is_folder));
        match place(&target) {
            Ok(()) => return Ok(target),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("every free name is taken"))
}

/// A folder itself, not a link to one.
pub(super) fn is_real_folder(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_dir())
}

/// Copies `src` into `dir` under a hidden staging name only this process uses, and returns it with
/// a snapshot of everything the copy read. On failure it removes the staging copy, which nothing
/// else knows of. Any `AlreadyExists` from inside the copy, as two names clashing on a drive that
/// ignores case, becomes a plain failure.
fn stage_copy(src: &Path, dir: &Path) -> io::Result<(PathBuf, Snapshot)> {
    for n in 0..1_000 {
        let staging = dir.join(format!(".crowbaros-files-{}-{n}.partial", std::process::id()));
        let mut started = false;
        let mut read = Snapshot::default();
        match copy_node(src, &staging, Path::new(""), &mut read, &mut started) {
            Ok(()) => return Ok((staging, read)),
            Err(e) if !started && e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => {
                if started {
                    let _ = remove_staging(&staging);
                }
                return Err(copy_failure(e));
            }
        }
    }
    Err(io::Error::other("no free staging name"))
}

/// A clash inside a copy is a failure of the copy, never a sign to try another name.
fn copy_failure(err: io::Error) -> io::Error {
    if err.kind() == io::ErrorKind::AlreadyExists {
        io::Error::other(format!("two names inside clash on the destination: {err}"))
    } else {
        err
    }
}

/// Copies `src` to the free name `dst`, and adds what it read to `read`, under `rel`.
/// `started` turns true once `dst` exists.
fn copy_node(src: &Path, dst: &Path, rel: &Path, read: &mut Snapshot, started: &mut bool) -> io::Result<()> {
    let meta = fs::symlink_metadata(src)?;
    let kind = meta.file_type();
    if kind.is_symlink() {
        std::os::unix::fs::symlink(fs::read_link(src)?, dst)?;
        *started = true;
        read.add(rel, &meta);
        return Ok(());
    }
    if kind.is_dir() {
        fs::DirBuilder::new().mode(0o700).create(dst)?;
        *started = true;
        read.add(rel, &meta);
        for item in fs::read_dir(src)? {
            let item = item?;
            let name = item.file_name();
            copy_node(&item.path(), &dst.join(&name), &rel.join(&name), read, &mut true)?;
        }
        if let Ok(modified) = meta.modified() {
            let _ = fs::File::open(dst).and_then(|d| d.set_modified(modified));
        }
        return fs::set_permissions(dst, meta.permissions());
    }
    if !kind.is_file() {
        return Err(not_a_file(src));
    }
    let mut input = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW)
        .open(src)?;
    let before = input.metadata()?;
    if !before.is_file() {
        return Err(not_a_file(src));
    }
    let mut output = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(dst)?;
    *started = true;
    io::copy(&mut input, &mut output)?;
    if changed_since(&before, &input.metadata()?) || identity(src)? != Node::of(rel, &before).id {
        return Err(io::Error::other(format!(
            "{} changed while it was being copied",
            src.display()
        )));
    }
    if let Ok(modified) = before.modified() {
        let _ = output.set_modified(modified);
    }
    read.add(rel, &before);
    output.set_permissions(without_set_id(&before))
}

fn not_a_file(path: &Path) -> io::Error {
    io::Error::other(format!(
        "{} is a pipe, socket, or device and cannot be copied",
        path.display()
    ))
}

/// The permissions a copied file gets: the original's, less setuid and setgid, as `cp` does. A copy
/// is owned by whoever copies it, and must not run as them with bits meant for the original's owner.
fn without_set_id(meta: &Metadata) -> fs::Permissions {
    fs::Permissions::from_mode(meta.permissions().mode() & 0o1777)
}

/// Whether a file was written to between two looks at it.
fn changed_since(before: &Metadata, after: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (
        before.size(),
        before.mtime(),
        before.mtime_nsec(),
        before.ctime(),
        before.ctime_nsec(),
    ) != (
        after.size(),
        after.mtime(),
        after.mtime_nsec(),
        after.ctime(),
        after.ctime_nsec(),
    )
}

/// Removes a staging copy, read-only folders included.
fn remove_staging(path: &Path) -> io::Result<()> {
    let meta = fs::symlink_metadata(path)?;
    if meta.is_dir() {
        fs::set_permissions(path, fs::Permissions::from_mode(0o700))?;
        for item in fs::read_dir(path)? {
            remove_staging(&item?.path())?;
        }
        fs::remove_dir(path)
    } else {
        fs::remove_file(path)
    }
}

/// What a copy between filesystems read: each thing under the copied path, parents before what
/// they hold, with which file it was and, for a file, its state.
#[derive(Default)]
pub(super) struct Snapshot {
    nodes: Vec<Node>,
}

struct Node {
    rel: PathBuf,
    id: (u64, u64),
    is_dir: bool,
    file: Option<Metadata>,
}

impl Node {
    fn of(rel: &Path, meta: &Metadata) -> Self {
        use std::os::unix::fs::MetadataExt;
        Node {
            rel: rel.to_path_buf(),
            id: (meta.dev(), meta.ino()),
            is_dir: meta.is_dir(),
            file: meta.is_file().then(|| meta.clone()),
        }
    }

    /// Where this is under `root`. The root itself is `root`, with no trailing slash, which a
    /// file's path does not resolve with.
    fn at(&self, root: &Path) -> PathBuf {
        if self.rel.as_os_str().is_empty() {
            root.to_path_buf()
        } else {
            root.join(&self.rel)
        }
    }

    /// Whether `now` is still this thing: the same file, and for a file, not written to since.
    fn holds(&self, now: &Metadata) -> bool {
        let same = Node::of(&self.rel, now);
        same.id == self.id
            && same.is_dir == self.is_dir
            && match &self.file {
                Some(before) => !changed_since(before, now),
                None => true,
            }
    }
}

impl Snapshot {
    fn add(&mut self, rel: &Path, meta: &Metadata) {
        self.nodes.push(Node::of(rel, meta));
    }

    /// Everything under `path` as it is now, in the order a copy reads it.
    fn take(path: &Path) -> io::Result<Self> {
        fn walk(path: &Path, rel: &Path, into: &mut Snapshot) -> io::Result<()> {
            let meta = fs::symlink_metadata(path)?;
            into.add(rel, &meta);
            if meta.is_dir() {
                for item in fs::read_dir(path)? {
                    let name = item?.file_name();
                    walk(&path.join(&name), &rel.join(&name), into)?;
                }
            }
            Ok(())
        }
        let mut snapshot = Snapshot::default();
        walk(path, Path::new(""), &mut snapshot)?;
        Ok(snapshot)
    }

    /// Whether everything under `root` now is exactly what this snapshot read: nothing added,
    /// removed, replaced, or written to.
    fn matches(&self, root: &Path) -> io::Result<bool> {
        if Snapshot::take(root)?.nodes.len() != self.nodes.len() {
            return Ok(false);
        }
        Ok(self
            .nodes
            .iter()
            .all(|was| fs::symlink_metadata(was.at(root)).is_ok_and(|now| was.holds(&now))))
    }
}

/// The device and inode of what is at `path`, without following a link.
fn identity(path: &Path) -> io::Result<(u64, u64)> {
    Ok(Node::of(Path::new(""), &fs::symlink_metadata(path)?).id)
}

/// Removes the original after a copy between filesystems, unless it is no longer what was copied:
/// anything under it added, removed, replaced, or written to since. Then it stays whole.
///
/// It removes only what the copy read, deepest first, so a file added in the moment after the check
/// stays, with the folders that hold it.
pub(super) fn remove_original(src: &Path, was: &Snapshot) -> io::Result<()> {
    if !was.matches(src)? {
        return Err(io::Error::other("it changed after it was copied, so it was kept"));
    }
    for node in was.nodes.iter().rev() {
        let path = node.at(src);
        let now = fs::symlink_metadata(&path)?;
        if !node.holds(&now) {
            return Err(io::Error::other(format!(
                "{} changed after it was copied, so it was kept",
                path.display()
            )));
        }
        if node.is_dir {
            fs::remove_dir(&path)?;
        } else {
            fs::remove_file(&path)?;
        }
    }
    Ok(())
}

/// Writes everything on the disk that holds `folder` out to it, names too.
pub(super) fn sync_disk(folder: &Path) -> io::Result<()> {
    rustix::fs::syncfs(fs::File::open(folder)?).map_err(Into::into)
}

/// Removes the original once its copy in `folder`, with all that was written beside it, is safe
/// from a loss of power. An original whose copy may not be stays.
pub(super) fn replace_original(
    src: &Path,
    was: &Snapshot,
    folder: &Path,
    sync: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<()> {
    sync(folder)?;
    remove_original(src, was)
}

/// Moves `src` into `dir` under a free name and never replaces anything. Between filesystems it
/// copies to staging and publishes the whole copy; it then returns the original's snapshot, and the
/// caller removes the original last. `reserve` runs before each name is tried, and `release` after
/// a name fails: the Trash uses them for its `.trashinfo`.
pub(super) fn move_into(
    src: &Path,
    expected: Option<&crate::FileTarget>,
    dir: &Path,
    name: &OsStr,
    mut reserve: impl FnMut(&Path) -> io::Result<()>,
    mut release: impl FnMut(&Path),
) -> io::Result<(PathBuf, Option<Snapshot>)> {
    let verify = || {
        if let Some(file) = expected
            && (!file.exists() || src != file.path() || file.verify().is_err())
        {
            return Err(io::Error::other("The file changed. Open it again before moving it."));
        }
        Ok(())
    };
    let is_folder = is_real_folder(src);
    let mut cross_device = false;
    let renamed = place_new(dir, name, is_folder, |dst| {
        reserve(dst)?;
        let moved = verify().and_then(|()| rename_noreplace(src, dst));
        if let Err(e) = &moved {
            cross_device = is_cross_device(e);
            release(dst);
            if cross_device {
                return Err(io::Error::other(e.to_string()));
            }
        }
        moved
    });
    if !cross_device {
        return renamed.map(|dst| (dst, None));
    }
    verify()?;
    let (staging, was) = stage_copy(src, dir)?;
    let published = place_new(dir, name, is_folder, |dst| {
        reserve(dst)?;
        verify()
            .and_then(|()| rename_noreplace(&staging, dst))
            .inspect_err(|_| release(dst))
    });
    if published.is_err() {
        let _ = remove_staging(&staging);
    }
    published.map(|dst| (dst, Some(was)))
}

pub(super) fn is_ancestor(src: &Path, dst_dir: &Path) -> bool {
    let src_canon = fs::canonicalize(src).unwrap_or_else(|_| src.to_path_buf());
    let dst_canon = fs::canonicalize(dst_dir).unwrap_or_else(|_| dst_dir.to_path_buf());
    dst_canon == src_canon || dst_canon.starts_with(&src_canon)
}

fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(x), Ok(y)) if x == y)
}

pub fn copy_entry(src: &Path, dst_dir: &Path) -> Result<PathBuf, String> {
    let is_folder = is_real_folder(src);
    if is_folder && is_ancestor(src, dst_dir) {
        return Err("Cannot copy a folder into itself.".into());
    }
    let name = file_name_of(src)?;
    let failed = |e: io::Error| format!("Could not copy “{}”: {e}", name.to_string_lossy());
    let (staging, _) = stage_copy(src, dst_dir).map_err(failed)?;
    let published = place_new(dst_dir, name, is_folder, |dst| rename_noreplace(&staging, dst));
    if published.is_err() {
        let _ = remove_staging(&staging);
    }
    published.map_err(failed)
}

/// A move that failed. `copied` says a whole copy was published and the original stayed.
#[derive(Debug)]
pub struct MoveFailure {
    pub message: String,
    pub copied: bool,
}

impl From<String> for MoveFailure {
    fn from(message: String) -> Self {
        MoveFailure { message, copied: false }
    }
}

/// Several moves that end together. What goes to another disk is copied, and its
/// originals stay until [`Moves::finish`], which writes that disk out once for all.
#[derive(Default)]
pub struct Moves {
    copied: Vec<Moved>,
}

struct Moved {
    src: PathBuf,
    was: Snapshot,
    dst: PathBuf,
}

impl Moves {
    /// Moves one more. One that was copied has its original until the end.
    pub fn add(&mut self, src: &Path, dst_dir: &Path) -> Result<PathBuf, MoveFailure> {
        if is_real_folder(src) && is_ancestor(src, dst_dir) {
            return Err(String::from("Cannot move a folder into itself.").into());
        }
        let name = file_name_of(src)?;
        if src.parent().is_some_and(|parent| same_folder(parent, dst_dir)) {
            return Ok(src.to_path_buf());
        }
        let (dst, copied) = move_into(src, None, dst_dir, name, |_| Ok(()), |_| {})
            .map_err(|e| format!("Could not move “{}”: {e}", name.to_string_lossy()))?;
        if let Some(was) = copied {
            self.copied.push(Moved {
                src: src.to_path_buf(),
                was,
                dst: dst.clone(),
            });
        }
        Ok(dst)
    }

    /// Removes the originals of what was copied. The failure is the first one's, and
    /// those after it are still removed.
    pub fn finish(self) -> Result<(), MoveFailure> {
        self.finish_with(sync_disk)
    }

    fn finish_with(self, mut sync: impl FnMut(&Path) -> io::Result<()>) -> Result<(), MoveFailure> {
        let mut written_out: Vec<(Option<u64>, Result<(), String>)> = Vec::new();
        let mut first = Ok(());
        for Moved { src, was, dst } in self.copied {
            let folder = dst.parent().unwrap_or(Path::new("/"));
            let disk = identity(folder).ok().map(|(disk, _)| disk);
            let known = written_out
                .iter()
                .find(|(known, _)| known.is_some() && *known == disk)
                .map(|(_, safe)| safe.clone());
            let safe = if let Some(safe) = known {
                safe
            } else {
                let safe = sync(folder).map_err(|error| error.to_string());
                written_out.push((disk, safe.clone()));
                safe
            };
            let removed = safe
                .map_err(io::Error::other)
                .and_then(|()| remove_original(&src, &was));
            if let (Err(error), Ok(())) = (removed, &first) {
                first = Err(MoveFailure {
                    message: format!(
                        "Copied “{}” to {}, but did not remove the original: {error}",
                        src.file_name().unwrap_or_default().to_string_lossy(),
                        dst.display()
                    ),
                    copied: true,
                });
            }
        }
        first
    }
}

pub fn duplicate_entry(src: &Path) -> Result<PathBuf, String> {
    let parent = src.parent().ok_or_else(|| "Cannot duplicate root.".to_string())?;
    copy_entry(src, parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    fn temp_dir(label: &str) -> PathBuf {
        tempfile::Builder::new().prefix(label).tempdir().unwrap().keep()
    }
    #[test]
    fn a_clash_inside_a_copy_is_a_failure_not_a_taken_name() {
        let clash = io::Error::from(io::ErrorKind::AlreadyExists);
        assert_ne!(copy_failure(clash).kind(), io::ErrorKind::AlreadyExists);
    }

    #[test]
    fn a_write_between_two_looks_counts_as_a_change() {
        let root = temp_dir("changed");
        let file = root.join("doc.txt");
        fs::write(&file, "one").unwrap();
        let before = fs::metadata(&file).unwrap();
        assert!(!changed_since(&before, &fs::metadata(&file).unwrap()));
        fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"two")
            .unwrap();
        assert!(changed_since(&before, &fs::metadata(&file).unwrap()));

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn replacing_a_chosen_file_while_reserving_its_name_cancels_the_move() {
        use std::os::unix::fs::MetadataExt;
        let local = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir_in("/dev/shm")
            .ok()
            .filter(|dir| dir.path().metadata().unwrap().dev() != local.path().metadata().unwrap().dev());
        for (index, dest) in std::iter::once(&local).chain(other.as_ref()).enumerate() {
            let src = local.path().join("picture");
            let replacement = local.path().join("new");
            fs::write(&src, b"original").unwrap();
            let expected = crate::FileTarget::inspect(&src).unwrap();
            let mut reservations = 0;
            let mut releases = 0;
            let result = move_into(
                &src,
                Some(&expected),
                dest.path(),
                OsStr::new("moved"),
                |_| {
                    reservations += 1;
                    if reservations == index + 1 {
                        fs::write(&replacement, b"replacement")?;
                        fs::rename(&replacement, &src)?;
                    }
                    Ok(())
                },
                |_| releases += 1,
            );
            assert!(result.is_err());
            assert_eq!(reservations, releases);
            assert_eq!(fs::read(&src).unwrap(), b"replacement");
            assert!(!dest.path().join("moved").exists());
        }
    }

    #[test]
    fn an_original_replaced_during_a_copy_is_kept() {
        let root = temp_dir("replaced");
        let src = root.join("doc.txt");
        fs::write(&src, "old").unwrap();
        let was = Snapshot::take(&src).unwrap();
        fs::write(root.join("doc.txt.new"), "new").unwrap();
        fs::rename(root.join("doc.txt.new"), &src).unwrap();
        assert!(remove_original(&src, &was).is_err());
        assert_eq!(fs::read_to_string(&src).unwrap(), "new");

        let was = Snapshot::take(&src).unwrap();
        fs::OpenOptions::new()
            .append(true)
            .open(&src)
            .unwrap()
            .write_all(b" and more")
            .unwrap();
        assert!(remove_original(&src, &was).is_err());
        assert_eq!(fs::read_to_string(&src).unwrap(), "new and more");

        let was = Snapshot::take(&src).unwrap();
        remove_original(&src, &was).unwrap();
        assert!(!src.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn moves_that_end_together_write_the_disk_out_once_and_keep_every_original_until_then() {
        use std::os::unix::fs::MetadataExt;
        let home = tempfile::tempdir().unwrap();
        let Some(other) = tempfile::tempdir_in("/dev/shm")
            .ok()
            .filter(|dir| dir.path().metadata().unwrap().dev() != home.path().metadata().unwrap().dev())
        else {
            return;
        };
        for works in [false, true] {
            let dst = tempfile::tempdir_in(other.path()).unwrap();
            let sources: Vec<_> = (0..20).map(|n| home.path().join(format!("{n}.jpg"))).collect();
            let mut moves = Moves::default();
            for src in &sources {
                fs::write(src, b"picture").unwrap();
                moves.add(src, dst.path()).unwrap();
            }
            let mut syncs = 0;
            let done = moves.finish_with(|folder| {
                syncs += 1;
                assert_eq!(folder, dst.path());
                assert!(
                    sources.iter().all(|src| src.exists()),
                    "none goes before the disk is written out"
                );
                if works {
                    sync_disk(folder)
                } else {
                    Err(io::Error::other("no power"))
                }
            });
            assert_eq!((syncs, done.is_ok()), (1, works));
            assert!(sources.iter().all(|src| src.exists() != works));
            assert_eq!(fs::read_dir(dst.path()).unwrap().count(), 20);
        }
    }

    #[test]
    fn an_original_goes_only_after_its_copy_is_written_out_and_stays_if_that_fails() {
        let root = tempfile::tempdir().unwrap();
        let folder = root.path().join("folder");
        fs::create_dir(&folder).unwrap();
        let src = root.path().join("clip.mp4");
        fs::write(&src, b"original").unwrap();
        let was = Snapshot::take(&src).unwrap();
        let failed = replace_original(&src, &was, &folder, |_| Err(io::Error::other("no power")));
        assert_eq!(failed.unwrap_err().to_string(), "no power");
        assert_eq!(fs::read(&src).unwrap(), b"original");

        let mut written_out = None;
        replace_original(&src, &was, &folder, |folder| {
            assert!(src.exists(), "the original is still there");
            written_out = Some(folder.to_owned());
            sync_disk(folder)
        })
        .unwrap();
        assert_eq!(written_out, Some(folder));
        assert!(!src.exists());

        fs::write(&src, b"original").unwrap();
        let was = Snapshot::take(&src).unwrap();
        let changed = replace_original(&src, &was, root.path(), |_| fs::write(&src, b"changed meanwhile"));
        assert!(changed.is_err());
        assert_eq!(fs::read(&src).unwrap(), b"changed meanwhile");
    }

    #[test]
    fn a_moved_folder_is_kept_when_anything_inside_changed_after_its_copy() {
        let root = temp_dir("folder-changed");
        let dst = root.join("dst");
        fs::create_dir(&dst).unwrap();
        let fresh = |label: &str| {
            let src = root.join(label);
            fs::create_dir_all(src.join("sub")).unwrap();
            fs::write(src.join("a.txt"), "a").unwrap();
            fs::write(src.join("sub/b.txt"), "b").unwrap();
            let (staging, was) = stage_copy(&src, &dst).unwrap();
            remove_staging(&staging).unwrap();
            (src, was)
        };

        let (src, was) = fresh("edited");
        fs::write(src.join("sub/b.txt"), "b, edited").unwrap();
        assert!(remove_original(&src, &was).is_err());
        assert_eq!(fs::read_to_string(src.join("sub/b.txt")).unwrap(), "b, edited");

        let (src, was) = fresh("added");
        fs::write(src.join("sub/new.txt"), "new").unwrap();
        assert!(remove_original(&src, &was).is_err());
        assert!(src.join("sub/new.txt").exists());

        let (src, was) = fresh("replaced");
        fs::write(root.join("other"), "a").unwrap();
        fs::rename(root.join("other"), src.join("a.txt")).unwrap();
        assert!(remove_original(&src, &was).is_err());
        assert!(src.join("a.txt").exists());

        let (src, was) = fresh("unchanged");
        remove_original(&src, &was).unwrap();
        assert!(!src.exists());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn the_fallback_refuses_to_move_a_folder_even_when_the_name_is_free() {
        let root = tempfile::tempdir().unwrap();
        let src = root.path().join("album");
        let dst = root.path().join("destination");
        fs::create_dir(&src).unwrap();
        fs::write(src.join("picture"), b"original").unwrap();
        let original = identity(&src).unwrap();

        for occupied in [false, true] {
            let destination = occupied.then(|| {
                fs::create_dir(&dst).unwrap();
                identity(&dst).unwrap()
            });
            let error = rename_noreplace_fallback(&src, &dst).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::Unsupported);
            assert_eq!(identity(&src).unwrap(), original);
            assert_eq!(fs::read(src.join("picture")).unwrap(), b"original");
            if let Some(expected) = destination {
                assert_eq!(identity(&dst).unwrap(), expected);
                assert!(fs::read_dir(&dst).unwrap().next().is_none());
            } else {
                assert_eq!(identity(&dst).unwrap_err().kind(), io::ErrorKind::NotFound);
            }
        }
    }

    #[test]
    fn the_fallback_rename_never_replaces_either() {
        let root = temp_dir("fallback");
        fs::write(root.join("a"), "a").unwrap();
        fs::write(root.join("b"), "b").unwrap();
        fs::create_dir(root.join("dir")).unwrap();

        let err = rename_noreplace_fallback(&root.join("a"), &root.join("b")).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read_to_string(root.join("a")).unwrap(), "a");
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");
        assert!(rename_noreplace_fallback(&root.join("dir"), &root.join("b")).is_err());
        assert_eq!(fs::read_to_string(root.join("b")).unwrap(), "b");

        rename_noreplace_fallback(&root.join("a"), &root.join("c")).unwrap();
        assert!(!root.join("a").exists());
        assert_eq!(fs::read_to_string(root.join("c")).unwrap(), "a");

        if !rustix::process::geteuid().is_root() {
            let locked = root.join("locked");
            fs::create_dir(&locked).unwrap();
            fs::write(locked.join("f"), "f").unwrap();
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o555)).unwrap();
            assert!(rename_noreplace_fallback(&locked.join("f"), &root.join("g")).is_err());
            assert!(!root.join("g").exists());
            assert!(locked.join("f").exists());
            fs::set_permissions(&locked, fs::Permissions::from_mode(0o755)).unwrap();
        }

        let _ = fs::remove_dir_all(&root);
    }
}
