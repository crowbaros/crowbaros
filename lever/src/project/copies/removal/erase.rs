use super::inspect::{DEPTH, measure};
use super::inventory::{Inventory, Saved};
use super::{
    Approved, CHANGED, Check, DIRECTORY, File, PREPARED, Path, ProjectCopy, ProjectError, Removal, Result, failure,
    identity, parent, prepared_name, root, under,
};
use rustix::fs::{AtFlags, Dir, FileType, RenameFlags, renameat_with, statat, unlinkat};
use rustix::io::Errno;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::os::unix::fs::PermissionsExt;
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
    removal: &'a Removal,
    name: String,
    erasing: bool,
}

fn rename(parent: &File, from: &str, to: &str) -> Result<()> {
    renameat_with(parent, from, parent, to, RenameFlags::NOREPLACE)?;
    parent.sync_all()?;
    Ok(())
}

fn empty(dir: &File, at: &Path, saved: &Saved) -> Result<()> {
    if at.components().count() > DEPTH {
        return Err(failure(INTERRUPTED));
    }
    let mode = dir.metadata()?.mode();
    if mode & 0o300 != 0o300 {
        dir.set_permissions(std::fs::Permissions::from_mode(mode | 0o300))?;
    }
    for entry in Dir::read_from(dir)? {
        let entry = entry?;
        let name = OsStr::from_bytes(entry.file_name().to_bytes());
        if name == "." || name == ".." {
            continue;
        }
        let path = at.join(name);
        let before = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        let flags = if FileType::from_raw_mode(before.st_mode) == FileType::Directory {
            let child = under(dir, Path::new(name), DIRECTORY)?;
            let meta = child.metadata()?;
            if before.st_ino != meta.ino() || before.st_dev != meta.dev() {
                return Err(failure(CHANGED));
            }
            saved.check(&path, &before, Some(&identity(&child)?))?;
            empty(&child, &path, saved)?;
            AtFlags::REMOVEDIR
        } else {
            saved.check(&path, &before, None)?;
            AtFlags::empty()
        };
        let now = statat(dir, name, AtFlags::SYMLINK_NOFOLLOW)?;
        if now.st_ino != before.st_ino
            || now.st_dev != before.st_dev
            || FileType::from_raw_mode(now.st_mode) != FileType::from_raw_mode(before.st_mode)
        {
            return Err(failure(CHANGED));
        }
        if flags.is_empty() {
            saved.check(&path, &now, None)?;
        }
        unlinkat(dir, name, flags)?;
    }
    Ok(())
}

fn reviewed_name(copy: &ProjectCopy, removal: &Removal) -> String {
    if removal.seal.starts_with(PREPARED) {
        prepared_name(copy)
    } else {
        copy.id.clone()
    }
}

impl<'a> Staged<'a> {
    fn open(approved: &'a Approved) -> Result<Option<Self>> {
        let Approved { copy, removal } = approved;
        let nonce = &removal.nonce;
        if nonce.len() != 32 || !nonce.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(failure(CHANGED));
        }
        let Some(parent) = parent(copy)? else { return Ok(None) };
        let occupied = |name: &str| !matches!(statat(&parent, name, AtFlags::SYMLINK_NOFOLLOW), Err(Errno::NOENT));
        let erasing = format!(".discard-{nonce}");
        if occupied(&erasing) {
            return Ok(Some(Self {
                parent,
                copy,
                removal,
                name: erasing,
                erasing: true,
            }));
        }
        let name = format!(".review-{nonce}");
        if !occupied(&name) {
            let from = reviewed_name(copy, removal);
            if root(&parent, &from, copy)?.is_none() {
                if root(&parent, &prepared_name(copy), copy)?.is_some() || root(&parent, &copy.id, copy)?.is_some() {
                    return Err(failure(CHANGED));
                }
                if let Some(saved) = Saved::read(&parent, removal)? {
                    saved.clear(&parent, removal)?;
                }
                return Ok(None);
            }
            if removal.seal == "missing" {
                return Err(failure(CHANGED));
            }
            renameat_with(&parent, &from, &parent, &name, RenameFlags::NOREPLACE)?;
        }
        Ok(Some(Self {
            parent,
            copy,
            removal,
            name,
            erasing: false,
        }))
    }

    fn directory(&self) -> Result<File> {
        root(&self.parent, &self.name, self.copy)?.ok_or_else(|| failure(CHANGED))
    }

    fn check(&self, check: &Check) -> Result<()> {
        let dir = self.directory()?;
        if !self.erasing {
            self.parent.sync_all()?;
            let path = Path::new(&self.copy.working.path).with_file_name(&self.name);
            let until = Instant::now() + super::super::TIME_LIMIT;
            let saved = Saved::read(&self.parent, self.removal)?.is_some();
            let inventory = if saved {
                Inventory::default()
            } else {
                Inventory::prepare(&self.parent)?
            };
            let measured = measure(self.copy, &dir, &path, until, inventory, check, None)?;
            let seal = self.removal.seal.strip_prefix(PREPARED).unwrap_or(&self.removal.seal);
            if measured.seal != seal || self.removal.automatic && measured.work != super::CopyWork::Clean {
                return Err(failure(CHANGED));
            }
            if !saved {
                measured.inventory.save(&self.parent, self.removal)?;
            }
        }
        Ok(())
    }

    fn restore(self) -> Result<()> {
        if self.erasing {
            return Err(failure(INTERRUPTED));
        }
        self.directory()?;
        rename(&self.parent, &self.name, &reviewed_name(self.copy, self.removal))?;
        if let Ok(Some(saved)) = Saved::read(&self.parent, self.removal) {
            saved.clear(&self.parent, self.removal)?;
        }
        Ok(())
    }

    fn erase<G>(self, hold_result: &impl Fn() -> Option<G>) -> Result<Outcome> {
        let saved = Saved::read(&self.parent, self.removal)?.ok_or_else(|| failure(CHANGED))?;
        let name = format!(".discard-{}", self.removal.nonce);
        if !self.erasing {
            self.directory()?;
            let permission = if self.removal.automatic {
                let Some(guard) = hold_result() else {
                    drop(saved);
                    self.restore()?;
                    return Ok(Outcome::Kept(failure(CHANGED)));
                };
                Some(guard)
            } else {
                None
            };
            rename(&self.parent, &self.name, &name)?;
            drop(permission);
        }
        let dir = root(&self.parent, &name, self.copy)?.ok_or_else(|| failure(CHANGED))?;
        empty(&dir, Path::new(""), &saved)?;
        root(&self.parent, &name, self.copy)?.ok_or_else(|| failure(CHANGED))?;
        unlinkat(&self.parent, name.as_str(), AtFlags::REMOVEDIR)?;
        self.parent.sync_all()?;
        saved.clear(&self.parent, self.removal)?;
        Ok(Outcome::Removed)
    }
}

#[cfg(test)]
pub(crate) fn remove(approved: &[Approved]) -> Vec<Outcome> {
    remove_if_applied(approved, &[], || None::<()>)
}

pub(crate) fn remove_if_applied<G>(
    approved: &[Approved],
    harnesses: &[(u32, u64)],
    hold_result: impl Fn() -> Option<G>,
) -> Vec<Outcome> {
    let staged: Vec<_> = approved.iter().map(Staged::open).collect();
    let check = Check::new(approved.iter().any(|item| item.removal.automatic), harnesses);
    let checked = staged
        .iter()
        .try_for_each(|step| match step {
            Ok(Some(folder)) => folder.check(&check),
            Ok(None) => Ok(()),
            Err(error) => Err(error.clone()),
        })
        .and_then(|()| {
            if approved.len() != 1 && approved.iter().any(|item| item.removal.automatic) {
                return Err(failure(CHANGED));
            }
            Ok(())
        });
    staged
        .into_iter()
        .map(|step| match step {
            Ok(None) => Outcome::Removed,
            Err(error) => Outcome::Kept(error),
            Ok(Some(folder)) => {
                if let Err(error) = &checked
                    && !folder.erasing
                {
                    return match folder.restore() {
                        Ok(()) => Outcome::Kept(error.clone()),
                        Err(_) => Outcome::Interrupted,
                    };
                }
                folder.erase(&hold_result).unwrap_or(Outcome::Interrupted)
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::copies::tests::Fixture;
    use crate::project::copies::tests::removal::{approved, made};
    use std::fs;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn interrupted() -> (Fixture, Vec<Approved>, PathBuf) {
        let fixture = Fixture::repository();
        let copy = made(&fixture);
        let path = Path::new(&copy.working.path);
        fs::create_dir(path.join("out")).unwrap();
        fs::write(path.join("out/file"), "contents").unwrap();
        let entries = approved(&[&copy]);
        let item = &entries[0];
        let staged = Staged::open(item).unwrap().unwrap();
        staged.check(&Check::new(false, &[])).unwrap();
        let name = format!(".discard-{}", item.removal.nonce);
        rename(&staged.parent, &staged.name, &name).unwrap();
        let hidden = path.with_file_name(name);
        fs::remove_file(hidden.join("page")).unwrap();
        (fixture, entries, hidden)
    }

    #[test]
    fn automatic_removal_needs_fresh_evidence_until_erasure_begins() {
        let fixture = Fixture::repository();
        let copy = made(&fixture);
        let path = Path::new(&copy.working.path);
        let mut entries = approved(&[&copy]);
        entries[0].removal.automatic = true;
        let staged = Staged::open(&entries[0]).unwrap().unwrap();
        staged.check(&Check::new(true, &[])).unwrap();
        assert!(!path.exists());
        assert!(matches!(remove(&entries).as_slice(), [Outcome::Kept(_)]));
        assert!(path.join("page").exists());
        assert!(matches!(
            remove_if_applied(&entries, &[], || None::<()>).as_slice(),
            [Outcome::Kept(_)]
        ));
        assert!(path.join("page").exists());
        let recovery = std::sync::Mutex::new(());
        assert!(matches!(
            remove_if_applied(&entries, &[], || recovery.try_lock().ok()).as_slice(),
            [Outcome::Removed]
        ));
        assert!(!path.exists());
    }

    #[test]
    fn retention_permission_covers_the_rename_and_ends_before_unlinking() {
        struct Permission<'a>(&'a Path);
        impl Drop for Permission<'_> {
            fn drop(&mut self) {
                assert_eq!(fs::read(self.0.join("page")).unwrap(), b"original");
            }
        }
        let fixture = Fixture::repository();
        let copy = made(&fixture);
        let mut entries = approved(&[&copy]);
        entries[0].removal.automatic = true;
        let path = Path::new(&copy.working.path);
        let nonce = &entries[0].removal.nonce;
        let erasing = path.with_file_name(format!(".discard-{nonce}"));
        let result = remove_if_applied(&entries, &[], || {
            assert!(path.with_file_name(format!(".review-{nonce}")).join("page").exists());
            assert!(path.with_file_name(format!(".approved-{nonce}")).is_file());
            assert!(!erasing.exists());
            Some(Permission(&erasing))
        });
        assert!(matches!(result.as_slice(), [Outcome::Removed]));
        assert!(!erasing.exists());
    }

    #[test]
    fn after_erasure_begins_an_automatic_removal_resumes_only_the_approved_inventory() {
        let (_fixture, mut entries, hidden) = interrupted();
        entries[0].removal.automatic = true;
        fs::write(hidden.join("later"), "not approved").unwrap();
        assert!(matches!(remove(&entries).as_slice(), [Outcome::Interrupted]));
        assert_eq!(fs::read(hidden.join("later")).unwrap(), b"not approved");
        fs::remove_file(hidden.join("later")).unwrap();
        assert!(matches!(remove(&entries).as_slice(), [Outcome::Removed]));
        assert!(!hidden.exists());
    }

    #[test]
    fn a_restart_checks_the_same_files_after_the_mount_number_changes() {
        let (_fixture, entries, hidden) = interrupted();
        let parent = parent(&entries[0].copy).unwrap().unwrap();
        let saved = Saved::read(&parent, &entries[0].removal).unwrap().unwrap();
        let root = File::open(&hidden).unwrap();
        let out = under(&root, Path::new("out"), DIRECTORY).unwrap();
        let id = identity(&out).unwrap();
        let mut dir = statat(&root, "out", AtFlags::SYMLINK_NOFOLLOW).unwrap();
        let mut file = statat(&out, "file", AtFlags::SYMLINK_NOFOLLOW).unwrap();
        dir.st_dev += 1;
        file.st_dev += 1;
        saved.check(Path::new("out"), &dir, Some(&id)).unwrap();
        saved.check(Path::new("out/file"), &file, None).unwrap();
        assert!(saved.check(Path::new("out"), &dir, Some("other")).is_err());
        file.st_ino += 1;
        assert!(saved.check(Path::new("out/file"), &file, None).is_err());
    }

    #[test]
    fn a_restart_can_finish_when_the_approved_folder_became_read_only() {
        let (_fixture, entries, hidden) = interrupted();
        fs::set_permissions(hidden.join("out"), fs::Permissions::from_mode(0o555)).unwrap();
        assert!(matches!(remove(&entries).as_slice(), [Outcome::Removed]));
        assert!(!hidden.exists());
    }

    #[test]
    fn a_restart_removes_the_remaining_approved_entries_and_their_inventory() {
        let (_fixture, entries, hidden) = interrupted();
        assert!(matches!(remove(&entries).as_slice(), [Outcome::Removed]));
        assert_eq!(fs::read_dir(hidden.parent().unwrap()).unwrap().count(), 0);
    }

    #[test]
    fn a_replaced_hidden_folder_stays_pending_until_its_original_returns() {
        for step in ["review", "discard"] {
            let fixture = Fixture::repository();
            let copy = made(&fixture);
            let entries = approved(&[&copy]);
            let job = Staged::open(&entries[0]).unwrap().unwrap();
            job.check(&Check::new(false, &[])).unwrap();
            let name = format!(".{step}-{}", job.removal.nonce);
            if step == "discard" {
                rename(&job.parent, &job.name, &name).unwrap();
            }
            let hidden = Path::new(&copy.working.path).with_file_name(name);
            let keep = hidden.with_file_name("kept");
            fs::rename(&hidden, &keep).unwrap();
            symlink(&fixture.source, &hidden).unwrap();
            assert!(matches!(remove(&entries).as_slice(), [Outcome::Interrupted]), "{step}");
            assert_eq!(fs::read_link(&hidden).unwrap(), fixture.source);
            assert_eq!(fs::read(fixture.source.join("page")).unwrap(), b"original");
            assert_eq!(fs::read(keep.join("page")).unwrap(), b"original");
            fs::remove_file(&hidden).unwrap();
            fs::rename(&keep, &hidden).unwrap();
            assert!(matches!(remove(&entries).as_slice(), [Outcome::Removed]), "{step}");
            assert_eq!(fs::read_dir(hidden.parent().unwrap()).unwrap().count(), 0);
        }
    }

    #[test]
    fn a_restart_never_deletes_a_late_file_replaced_subtree_or_link() {
        for change in ["new", "edit", "directory", "link", "missing", "corrupt", "inventory"] {
            let (_fixture, entries, hidden) = interrupted();
            let saved = hidden.with_file_name("safe");
            let out = hidden.join("out");
            let file = out.join("file");
            let preserved = match change {
                "new" => out.join("later"),
                "edit" => file.clone(),
                "directory" => {
                    fs::rename(&out, &saved).unwrap();
                    fs::create_dir(&out).unwrap();
                    file.clone()
                }
                "link" => {
                    fs::rename(&out, &saved).unwrap();
                    symlink(&saved, &out).unwrap();
                    saved.join("file")
                }
                _ => {
                    let inventory = hidden.with_file_name(format!(".approved-{}", entries[0].removal.nonce));
                    fs::rename(&inventory, &saved).unwrap();
                    match change {
                        "inventory" => symlink(&file, &inventory).unwrap(),
                        "missing" => (),
                        _ => fs::write(&inventory, [1; 32]).unwrap(),
                    }
                    file.clone()
                }
            };
            fs::write(&preserved, "new work").unwrap();
            assert!(
                matches!(remove(&entries).as_slice(), [Outcome::Interrupted]),
                "{change}"
            );
            assert_eq!(fs::read(&preserved).unwrap(), b"new work", "{change}");
        }
    }
}
