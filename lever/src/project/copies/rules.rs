use super::super::entries::{Ignores, changed, git_metadata, open_entry};
use super::stage::DIRECTORY;
use super::{CopyExclusion, File, Path, Progress, Result, below};
use rustix::fs::{AtFlags, FileType, Stat, statat};
use rustix::io::Errno;

#[derive(Clone, Copy)]
pub(super) struct Within {
    pub(super) device: u64,
    pub(super) hidden: Option<CopyExclusion>,
}

pub(super) enum Found {
    Gone,
    Named(CopyExclusion),
    Unusable(CopyExclusion),
    Folder(File, Option<CopyExclusion>),
    File(Stat, bool),
}

pub(super) fn find(
    progress: &Progress<'_>,
    ignores: &Ignores,
    dir: &File,
    path: &Path,
    within: Within,
) -> Result<Found> {
    if let Some(why) = progress.left_out(path) {
        return Ok(Found::Named(why));
    }
    let name = path.file_name().ok_or_else(changed)?;
    let stat = match statat(dir, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(Errno::NOENT) => return Ok(Found::Gone),
        Err(error) => return Err(error.into()),
    };
    let kind = FileType::from_raw_mode(stat.st_mode);
    let hidden = hidden(progress, ignores, path, kind, within.hidden);
    let committed = hidden == Some(CopyExclusion::Sensitive);
    let kept = if committed {
        below(&progress.committed, path, kind)
    } else {
        below(&progress.tracked, path, kind)
    };
    if let (Some(why), false) = (hidden, kept) {
        return Ok(Found::Named(why));
    }
    if stat.st_dev != within.device {
        return Ok(Found::Unusable(CopyExclusion::Special));
    }
    Ok(match kind {
        FileType::Directory => {
            let (child, _) = open_entry(dir, name, DIRECTORY, &stat)?;
            if git_metadata(&child)? {
                Found::Unusable(CopyExclusion::GitMetadata)
            } else {
                Found::Folder(child, hidden)
            }
        }
        FileType::RegularFile if stat.st_nlink == 1 => Found::File(stat, committed),
        FileType::RegularFile if stat.st_nlink == 0 => return Err(changed()),
        FileType::Symlink | FileType::RegularFile => Found::Unusable(CopyExclusion::Link),
        _ => Found::Unusable(CopyExclusion::Special),
    })
}

fn hidden(
    progress: &Progress<'_>,
    ignores: &Ignores,
    path: &Path,
    kind: FileType,
    parent: Option<CopyExclusion>,
) -> Option<CopyExclusion> {
    let named = progress.reason(path);
    if [parent, named].contains(&Some(CopyExclusion::Sensitive)) {
        return Some(CopyExclusion::Sensitive);
    }
    parent.or(named).or_else(|| {
        let ignored = ignores.matched(path, kind == FileType::Directory);
        ignored.then_some(CopyExclusion::Ignored)
    })
}
