use super::super::entries::{changed, git_metadata};
use super::super::recovery::copy::{SavedFiles, unavailable};
use super::settings::{Found, look};
use super::{CopyExclusion, CopySource, File, Ignores, Path, Progress, Result, files, git, identity};
use git2::Repository;
use rustix::fs::{AtFlags, statat};
use rustix::io::Errno;
use std::collections::BTreeSet;
use std::io::Write;
use std::ops::Bound::{Excluded, Unbounded};

struct Folder<'a> {
    path: &'a Path,
    current: Option<File>,
    levels: usize,
    ignored: bool,
}

fn current(parent: Option<&File>, name: &Path, outside: &BTreeSet<&str>) -> Result<Option<File>> {
    let Some(parent) = parent else {
        return Ok(None);
    };
    let dir = match look(parent, name)? {
        Found::Folder(dir) => dir,
        Found::Missing | Found::File(..) => return Ok(None),
        Found::Other => return Err(unavailable()),
    };
    if outside.contains(identity(&dir)?.as_str())
        || git_metadata(&dir)?
        || !matches!(statat(&dir, ".git", AtFlags::SYMLINK_NOFOLLOW), Err(Errno::NOENT))
    {
        return Err(unavailable());
    }
    Ok(Some(dir))
}

fn selected<'a>(
    source: &CopySource,
    root: &File,
    saved: &'a SavedFiles,
    progress: &mut Progress<'_>,
) -> Result<Vec<(&'a Path, bool)>> {
    let (_, start) = source.saved.as_ref().ok_or_else(unavailable)?;
    let outside = start
        .registered
        .iter()
        .chain(&start.scope.excluded_identities)
        .map(String::as_str)
        .collect();
    let root_path = Path::new(&source.read().path);
    let tracked = git::tracked(root_path)?;
    let mut ignores = Ignores::default();
    let here = Path::new("");
    if let Some(rules) = git::info_exclude(root_path)? {
        ignores.add(here, &rules)?;
    }
    ignores.read(root, here)?;
    let mut stack = vec![Folder {
        path: here,
        current: Some(root.try_clone()?),
        levels: ignores.stack.len(),
        ignored: false,
    }];
    let mut selected = Vec::new();
    let mut skipped: Option<&Path> = None;
    for (path, folder) in saved.paths() {
        progress.check()?;
        if skipped.is_some_and(|dir| path.starts_with(dir)) {
            continue;
        }
        while stack.last().is_some_and(|dir| Some(dir.path) != path.parent()) {
            stack.pop();
        }
        let parent = stack.last().ok_or_else(unavailable)?;
        ignores.stack.truncate(parent.levels);
        let ignored = parent.ignored || ignores.matched(path, folder);
        let kept = || {
            if folder {
                tracked
                    .range::<Path, _>((Excluded(path), Unbounded))
                    .next()
                    .is_some_and(|item| item.starts_with(path))
            } else {
                tracked.contains(path)
            }
        };
        if let Some(reason) = progress
            .reason(path)
            .or_else(|| (ignored && !kept()).then_some(CopyExclusion::Ignored))
        {
            progress.skip(path, reason);
            skipped = folder.then_some(path);
            continue;
        }
        if folder {
            let name = Path::new(path.file_name().ok_or_else(unavailable)?);
            let current = current(parent.current.as_ref(), name, &outside)?;
            if let Some(dir) = &current {
                ignores.read(dir, path)?;
            }
            stack.push(Folder {
                path,
                current,
                levels: ignores.stack.len(),
                ignored,
            });
        }
        selected.push((path, folder));
    }
    Ok(selected)
}

pub(super) fn write(
    source: &CopySource,
    root: &File,
    dest: &File,
    repository: Option<&Repository>,
    progress: &mut Progress<'_>,
) -> Result<()> {
    let (keeper, start) = source.saved.as_ref().ok_or_else(unavailable)?;
    if git_metadata(root)? {
        return Err(unavailable());
    }
    let saved = start.read(keeper, &progress.request.project, source.read())?;
    let entries = selected(source, root, &saved, progress)?;
    let mut stack = vec![(Path::new(""), dest.try_clone()?)];
    for &(path, folder) in &entries {
        progress.visit(path)?;
        while stack.last().is_some_and(|(dir, _)| Some(*dir) != path.parent()) {
            stack.pop();
        }
        let (_, parent) = stack.last().ok_or_else(unavailable)?;
        let name = path.file_name().ok_or_else(unavailable)?;
        if folder {
            stack.push((path, files::new_folder(parent, name)?));
        } else {
            let (bytes, executable) = saved.file(path)?;
            let size = bytes.len() as u64;
            progress.charge(size)?;
            files::new_file(parent, name, executable)?.write_all(&bytes)?;
            let id = repository.map(|git| git.blob(&bytes)).transpose()?;
            progress.wrote(path, executable, size, id);
        }
    }
    if selected(source, root, &saved, progress)? != entries {
        return Err(changed());
    }
    progress.omissions = saved.omissions;
    Ok(())
}
