use super::inspect::{DEPTH, measure};
use super::{
    Approved, CHANGED, DIRECTORY, File, Path, ProjectCopy, ProjectError, Result, failure, parent, root, under,
};
use rustix::fs::{AtFlags, Dir, FileType, RenameFlags, renameat_with, statat, unlinkat};
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

const INTERRUPTED: &str = "Lever couldn’t finish removing this copy. Check access to its folder and restart Lever.";

pub(crate) enum Outcome {
    Removed,
    Kept(ProjectError),
    Interrupted,
}

struct Staged<'a> {
    parent: File,
    copy: &'a ProjectCopy,
    name: String,
    erasing: bool,
}

fn rename(parent: &File, from: &str, to: &str) -> Result<()> {
    renameat_with(parent, from, parent, to, RenameFlags::NOREPLACE)?;
    parent.sync_all()?;
    Ok(())
}

fn empty(dir: &File, depth: usize) -> Result<()> {
    if depth > DEPTH {
        return Err(failure(INTERRUPTED));
    }
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let before = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let flags = if FileType::from_raw_mode(before.st_mode) == FileType::Directory {
            let child = under(dir, Path::new(name), DIRECTORY)?;
            let meta = child.metadata()?;
            if before.st_ino != meta.ino() || before.st_dev != meta.dev() {
                return Err(failure(CHANGED));
            }
            empty(&child, depth + 1)?;
            AtFlags::REMOVEDIR
        } else {
            AtFlags::empty()
        };
        let now = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if now.st_ino != before.st_ino || now.st_dev != before.st_dev || now.st_mode != before.st_mode {
            return Err(failure(CHANGED));
        }
        unlinkat(dir, name, flags)?;
    }
    Ok(())
}

impl<'a> Staged<'a> {
    fn open(approved: &'a Approved) -> Result<Option<Self>> {
        let Approved { copy, removal } = approved;
        let nonce = &removal.nonce;
        if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failure(CHANGED));
        }
        let Some(parent) = parent(copy)? else { return Ok(None) };
        let erasing = format!(".discard-{nonce}");
        if root(&parent, &erasing, copy)?.is_some() {
            return Ok(Some(Self {
                parent,
                copy,
                name: erasing,
                erasing: true,
            }));
        }
        let name = format!(".review-{nonce}");
        let staged = root(&parent, &name, copy)?.is_some();
        if !staged {
            if root(&parent, &copy.id, copy)?.is_none() {
                if root(&parent, &format!(".preparing-{}", copy.id), copy)?.is_some() {
                    return Err(failure(CHANGED));
                }
                return Ok(None);
            }
            if removal.seal == "missing" {
                return Err(failure(CHANGED));
            }
            renameat_with(&parent, &copy.id, &parent, &name, RenameFlags::NOREPLACE)?;
        }
        Ok(Some(Self {
            parent,
            copy,
            name,
            erasing: false,
        }))
    }

    fn directory(&self) -> Result<File> {
        root(&self.parent, &self.name, self.copy)?.ok_or_else(|| failure(CHANGED))
    }

    fn check(&self, seal: &str) -> Result<()> {
        if !self.erasing {
            self.parent.sync_all()?;
            let path = Path::new(&self.copy.working.path).with_file_name(&self.name);
            let until = Instant::now() + super::super::TIME_LIMIT;
            if measure(self.copy, &self.directory()?, &path, until)?.seal != seal {
                return Err(failure(CHANGED));
            }
        }
        Ok(())
    }

    fn restore(self) -> Result<()> {
        if self.erasing {
            return Err(failure(INTERRUPTED));
        }
        self.directory()?;
        rename(&self.parent, &self.name, &self.copy.id)
    }

    fn erase(self, nonce: &str) -> Result<()> {
        let name = format!(".discard-{nonce}");
        if !self.erasing {
            self.directory()?;
            rename(&self.parent, &self.name, &name)?;
        }
        let dir = root(&self.parent, &name, self.copy)?.ok_or_else(|| failure(CHANGED))?;
        empty(&dir, 0)?;
        root(&self.parent, &name, self.copy)?.ok_or_else(|| failure(CHANGED))?;
        unlinkat(&self.parent, name.as_str(), AtFlags::REMOVEDIR)?;
        self.parent.sync_all()?;
        Ok(())
    }
}

pub(crate) fn remove(approved: &[Approved]) -> Vec<Outcome> {
    let staged: Vec<_> = approved.iter().map(Staged::open).collect();
    let checked = staged.iter().zip(approved).try_for_each(|(step, item)| match step {
        Ok(Some(folder)) => folder.check(&item.removal.seal),
        Ok(None) => Ok(()),
        Err(error) => Err(error.clone()),
    });
    staged
        .into_iter()
        .zip(approved)
        .map(|(step, item)| {
            if let Err(error) = &checked
                && !matches!(&step, Ok(Some(folder)) if folder.erasing)
            {
                return match step {
                    Ok(Some(folder)) => match folder.restore() {
                        Ok(()) => Outcome::Kept(error.clone()),
                        Err(_) => Outcome::Interrupted,
                    },
                    _ => Outcome::Kept(error.clone()),
                };
            }
            match step {
                Ok(None) => Outcome::Removed,
                Ok(Some(folder)) => match folder.erase(&item.removal.nonce) {
                    Ok(()) => Outcome::Removed,
                    Err(_) => Outcome::Interrupted,
                },
                Err(error) => Outcome::Kept(error),
            }
        })
        .collect()
}
