mod journal;

use super::super::{
    CopySource, CopyStart, CreateProjectCopy, File, MAX_BLOB, Path, PathBuf, Progress, ProjectCopy, Result, files,
    invalid, prepare, settings, stage, verify,
};
use super::{CopyGit, GitSource, Index, Objects, Oid, Repository, Snapshot, source};
use crate::observation::Observation;
use crate::project::entries::{open_entry, unchanged};
use journal::{Journal, Lock, Stamp, folder, read, stamp};
use rustix::fs::{AtFlags, Dir, FileType, RenameFlags, renameat_with, statat};
use rustix::io::Errno;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::sync::{atomic::AtomicBool, mpsc};
use std::time::Instant;

const EDITED: &str = "The copy has edits of its own. Keep that work in this copy.";
const COMMITTED: &str = "The copy has a different commit from the one it was given. Keep those commits in this copy.";
const MOVED: &str = "The copy’s Git branch or comparison commits changed.";
const COLLISION: &str = "A file in the copy, possibly ignored build output, is in the way of the new revision.";
const UNCOMMITTED: &str = "The copy starts with uncommitted work. Keep that work in this copy.";

type Tree = BTreeMap<PathBuf, (Oid, u32)>;

pub(crate) struct Review {
    pub(crate) copy: ProjectCopy,
    pub(crate) read: Option<Observation>,
    accept: mpsc::Sender<()>,
}

impl Review {
    pub(crate) fn accept(&self) {
        let _ = self.accept.send(());
    }
}

fn paths(index: &Index) -> Result<Tree> {
    let mut files = Tree::new();
    for entry in index.iter() {
        let extra = git2::IndexEntryExtendedFlag::from_bits_retain(entry.flags_extended);
        let flags = git2::IndexEntryFlag::from_bits_retain(entry.flags);
        if extra.is_skip_worktree()
            || extra.is_intent_to_add()
            || flags.is_valid()
            || !matches!(entry.mode, 0o100644 | 0o100755)
        {
            return Err(invalid("The copy has staged edits or special index entries."));
        }
        let path = PathBuf::from(OsStr::from_bytes(&entry.path));
        if files.insert(path, (entry.id, entry.mode)).is_some() {
            return Err(invalid(EDITED));
        }
    }
    Ok(files)
}

fn untracked(dir: &File, relative: &Path, tracked: &Tree, progress: &mut Progress<'_>) -> Result<()> {
    let before = dir.metadata()?;
    let depth = progress.ignores.stack.len();
    progress.ignores.read(dir, relative)?;
    for item in Dir::read_from(dir)? {
        let item = item?;
        let name = OsStr::from_bytes(item.file_name().to_bytes());
        if name == "." || name == ".." || relative.as_os_str().is_empty() && name == ".git" {
            continue;
        }
        let path = relative.join(name);
        progress.visit(&path)?;
        if tracked.contains_key(&path) {
            continue;
        }
        let stat = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let is_dir = FileType::from_raw_mode(stat.st_mode) == FileType::Directory;
        if progress.ignores.matched(&path, is_dir) {
            continue;
        }
        if !is_dir || stat.st_dev != before.dev() {
            return Err(invalid(
                "The copy has untracked files of its own. Keep those files in this copy.",
            ));
        }
        let child = open_entry(dir, name, stage::DIRECTORY, &stat)?.0;
        untracked(&child, &path, tracked, progress)?;
    }
    progress.ignores.stack.truncate(depth);
    unchanged(dir, &before)
}

fn clean(root: &File, tree: &Tree, progress: &mut Progress<'_>) -> Result<BTreeMap<PathBuf, Stamp>> {
    let mut checked = BTreeMap::new();
    for (path, &(id, mode)) in tree {
        progress.check()?;
        let Some((was, data)) = read(root, path, MAX_BLOB)? else {
            return Err(invalid(EDITED));
        };
        progress.charge(data.len() as u64)?;
        if was.id != id || was.executable() != (mode == 0o100755) {
            return Err(invalid(EDITED));
        }
        checked.insert(path.clone(), was);
    }
    untracked(root, Path::new(""), tree, progress)?;
    Ok(checked)
}

fn references(git: &GitSource, saved: &CopyGit, head: Oid) -> Result<()> {
    let reference = |name: &str| source::reference(&git.common, name);
    if git.branch.as_ref() != Some(&saved.branch) {
        return Err(invalid(MOVED));
    }
    if git.revision != Some(head) || reference(&format!("refs/heads/{}", saved.branch))? != Some(head) {
        return Err(invalid(COMMITTED));
    }
    if reference("refs/lever-start")? != Some(head) {
        return Err(invalid(UNCOMMITTED));
    }
    let compared = saved.compared.as_ref().map(|base| &base.revision);
    if reference("refs/lever-base")?.map(|id| id.to_string()).as_ref() != compared
        || reference("refs/lever-previous")?.map(|id| id.to_string()) != saved.previous_revision
    {
        return Err(invalid(MOVED));
    }
    Ok(())
}

fn committed(git: &GitSource, stage: &File, repo: &Repository, head: Oid, progress: &mut Progress<'_>) -> Result<Tree> {
    let objects = Objects::open(git, stage, "lever-prior", progress)?;
    let mut snapshot = Snapshot::new(&objects, repo, Index::new()?, false)?;
    if snapshot.base(progress, repo, head, None)?.id != head {
        return Err(invalid(MOVED));
    }
    let tree = paths(&snapshot.index)?;
    drop(snapshot);
    objects.close()?;
    Ok(tree)
}

fn transfer_objects(stage: &File, root: &File, progress: &Progress<'_>) -> Result<()> {
    let top = Path::new(".git/objects");
    let incoming = folder(stage, top, false)?;
    let objects = folder(root, top, false)?;
    let hex = |name: &OsStr, n| name.len() == n && name.as_bytes().iter().all(u8::is_ascii_hexdigit);
    for entry in Dir::read_from(&incoming)? {
        let entry = entry?;
        let prefix = OsStr::from_bytes(entry.file_name().to_bytes());
        if !hex(prefix, 2) {
            continue;
        }
        let from = folder(&incoming, Path::new(prefix), false)?;
        let to = folder(&objects, Path::new(prefix), true)?;
        for item in Dir::read_from(&from)? {
            progress.check()?;
            let item = item?;
            let name = OsStr::from_bytes(item.file_name().to_bytes());
            if !hex(name, 38) {
                continue;
            }
            match renameat_with(&from, name, &to, name, RenameFlags::NOREPLACE) {
                Ok(()) => {}
                Err(Errno::EXIST) if matches!(settings::look(&to, Path::new(name))?, settings::Found::File(..)) => {}
                Err(err) => return Err(err.into()),
            }
        }
    }
    Ok(())
}

fn shallow(root: &File, stage: &File, journal: &mut Journal) -> Result<()> {
    let path = Path::new(".git/shallow");
    let Some((_, new)) = read(stage, path, 1024)? else {
        return Ok(());
    };
    let old = read(root, path, 1024 * 1024)?;
    let mut ids = BTreeSet::new();
    for bytes in old.iter().map(|(_, data)| data).chain([&new]) {
        for line in std::str::from_utf8(bytes).map_err(|_| invalid(MOVED))?.lines() {
            ids.insert(source::oid(line)?);
        }
    }
    let data: String = ids.into_iter().map(|id| format!("{id}\n")).collect();
    journal.put(path, old.map(|(stamp, _)| stamp), data.as_bytes())
}

fn install_files(
    journal: &mut Journal,
    stage: &File,
    from: &Tree,
    to: &Tree,
    checked: &BTreeMap<PathBuf, Stamp>,
    progress: &Progress<'_>,
) -> Result<()> {
    let mut pruned = BTreeSet::new();
    for (path, item) in from {
        if to.get(path) != Some(item) {
            progress.check()?;
            let before = checked.get(path).copied().ok_or_else(|| invalid(EDITED))?;
            let incoming = to.contains_key(path).then_some((stage, path.as_path()));
            journal.replace(path, Some(before), incoming)?;
            if incoming.is_none() {
                pruned.extend(path.ancestors().skip(1).filter(|path| !path.as_os_str().is_empty()));
            }
        }
    }
    for directory in pruned.into_iter().rev() {
        progress.check()?;
        if !to
            .range(directory.to_owned()..)
            .next()
            .is_some_and(|(file, _)| file != directory && file.starts_with(directory))
        {
            journal.prune(directory)?;
        }
    }
    for path in to.keys().filter(|path| !from.contains_key(*path)) {
        progress.check()?;
        journal.replace(path, None, Some((stage, path)))?;
    }
    Ok(())
}

fn lock(root: &File, branch: &str) -> Result<Vec<Lock>> {
    [
        ".git/HEAD",
        ".git/index",
        ".git/shallow",
        ".git/packed-refs",
        ".git/refs/lever-base",
        ".git/refs/lever-start",
        ".git/refs/lever-previous",
        branch,
    ]
    .iter()
    .map(|name| Lock::take(root, Path::new(&format!("{name}.lock"))))
    .collect()
}

pub(crate) fn update(
    request: &CreateProjectCopy,
    source: CopySource,
    state: &Path,
    (cancel, deadline): (&AtomicBool, Instant),
    old: &ProjectCopy,
    permit: impl FnOnce() -> Result<()>,
) -> Result<(Review, Journal)> {
    if old.project != request.project
        || old.source != source.project
        || old.from != source.givers()
        || old.requested_exclusions != request.exclude
        || source.task.is_none()
        || !matches!(&request.start, CopyStart::Revision(id) if source::oid(id).is_ok())
    {
        return Err(invalid(
            "This child’s copy belongs to a different project or starting folder.",
        ));
    }
    let saved = old.git.as_ref().ok_or_else(|| invalid(MOVED))?;
    let head = source::oid(saved.base_revision.as_deref().ok_or_else(|| invalid(MOVED))?)?;
    let state = std::path::absolute(state)?;
    let mut progress = Progress::new(request, source.task.as_ref(), cancel, deadline);
    let (stage, mut copy, read) = prepare(&source, &state, &mut progress)?;
    let repo = Repository::open(stage::pinned(&stage.directory))?;
    let next = copy.git.as_mut().ok_or_else(|| invalid(MOVED))?;
    let tip = source::oid(next.base_revision.as_deref().ok_or_else(|| invalid(MOVED))?)?;
    if repo.refname_to_id("refs/lever-start")? != tip {
        return Err(invalid("The new revision needs uncommitted settings or files."));
    }
    let to = paths(&repo.index()?)?;
    let root = verify(&old.working)?;
    let path = Path::new(&old.working.path);
    source::verify_branch(path, &saved.branch)?;
    let mut checking = Progress::new(request, None, cancel, deadline);
    let git = GitSource::open(path, &CopyStart::Current, &next.branch, &checking)?.ok_or_else(|| invalid(MOVED))?;
    references(&git, saved, head)?;
    let from = committed(&git, &stage.directory, &repo, head, &mut checking)?;
    drop(repo);
    let mut checking = Progress::new(request, None, cancel, deadline);
    let index = Path::new(".git/index");
    let original_index = stamp(&root, index)?.ok_or_else(|| invalid(EDITED))?;
    let actual = git.index(&mut checking)?.ok_or_else(|| invalid(EDITED))?;
    if paths(&actual)? != from {
        return Err(invalid("The copy has staged edits. Keep those edits in this copy."));
    }
    let checked = clean(&root, &from, &mut checking)?;
    permit()?;
    progress.check()?;
    source.verify()?;
    verify(&old.working)?;
    let branch = format!(".git/refs/heads/{}", saved.branch);
    let (accept, decision) = mpsc::channel();
    let mut journal = Journal::new(root.try_clone()?, decision)?;
    journal.lock(lock(&root, &branch)?);
    let refs = [
        (".git/refs/lever-previous", head),
        (".git/refs/lever-start", tip),
        (&branch, tip),
    ]
    .into_iter()
    .skip(usize::from(head == tip))
    .map(|(name, id)| {
        let path = Path::new(name);
        Ok((path, id, stamp(&root, path)?))
    })
    .collect::<Result<Vec<_>>>()?;
    source::verify_branch(path, &saved.branch)?;
    references(&git, saved, head)?;
    if stamp(&root, index)? != Some(original_index) {
        return Err(invalid("The copy’s index changed during preparation."));
    }
    install_files(&mut journal, &stage.directory, &from, &to, &checked, &progress)?;
    let mut installed = Progress::new(request, None, cancel, deadline);
    if let Some(rules) = git.exclude()? {
        installed.ignores.add(Path::new(""), &rules)?;
    }
    clean(&root, &to, &mut installed)?;
    let original = source.verify()?;
    let copies = state.join("copies");
    let rules = settings::found(&original, &source, &copies, &mut progress)?;
    settings::confirm(&rules, &original, &source, &copies, &root, &mut progress)?;
    transfer_objects(&stage.directory, &root, &progress)?;
    shallow(&root, &stage.directory, &mut journal)?;
    journal.replace(index, Some(original_index), Some((&stage.directory, index)))?;
    references(&git, saved, head)?;
    for (path, id, before) in refs {
        journal.put(path, before, format!("{id}\n").as_bytes())?;
    }
    verify(&old.working)?;
    source::verify_branch(path, &saved.branch)?;
    progress.check()?;
    next.previous_revision.clone_from(if head == tip {
        &saved.previous_revision
    } else {
        &saved.base_revision
    });
    next.compared.clone_from(&saved.compared);
    next.branch.clone_from(&saved.branch);
    copy.working.clone_from(&old.working);
    copy.id.clone_from(&old.id);
    copy.key.clone_from(&old.key);
    copy.created_at = old.created_at;
    Ok((Review { copy, read, accept }, journal))
}
