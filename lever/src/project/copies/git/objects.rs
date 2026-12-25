use super::super::{MAX_BYTES, open_folder};
use super::source::{GitSource, object_at};
use super::{File, MAX_BLOB, Progress, Result, failure, pinned};
use git2::{ObjectType, Odb, Oid, Repository};
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

pub(super) struct Objects {
    source: PathBuf,
    view: PathBuf,
    _packs: Vec<File>,
    pub(super) repository: Repository,
}

pub(super) struct LooseObject {
    link: PathBuf,
    _file: File,
}

impl Drop for LooseObject {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.link);
    }
}

fn packs(source: &Path, view: &Path, progress: &Progress<'_>) -> Result<Vec<File>> {
    let dir = match open_folder(source) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(error.into()),
    };
    fs::create_dir(view)?;
    let mut files = Vec::new();
    for (n, entry) in fs::read_dir(pinned(&dir))?.enumerate() {
        progress.check()?;
        if n >= 512 || files.len() >= 128 {
            return Err(failure(
                "This repository has too many Git pack files. Repack it before copying.",
            ));
        }
        let name = entry?.file_name();
        let limit = match Path::new(&name).extension().and_then(|s| s.to_str()) {
            Some("idx") => 128 * 1024 * 1024,
            Some("pack") => MAX_BYTES,
            _ => continue,
        };
        let file = object_at(&source.join(&name), limit)?
            .ok_or_else(|| failure("The Git pack files changed during the copy. Try again."))?;
        symlink(pinned(&file), view.join(name))?;
        files.push(file);
    }
    Ok(files)
}

impl Objects {
    pub(super) fn open(git: &GitSource, dest: &File, name: &str, progress: &Progress<'_>) -> Result<Self> {
        let source = git.common.join("objects");
        let view = pinned(dest).join(".git").join(name);
        fs::create_dir(&view)?;
        let packs = packs(&source.join("pack"), &view.join("pack"), progress)?;
        let db = Odb::new()?;
        db.add_disk_alternate(view.to_str().ok_or_else(|| failure("Missing Git working folder."))?)?;
        Ok(Self {
            source,
            view,
            _packs: packs,
            repository: Repository::from_odb(db)?,
        })
    }

    pub(super) fn pin(&self, id: Oid) -> Result<Option<LooseObject>> {
        let name = id.to_string();
        let (prefix, leaf) = name.split_at(2);
        let Some(file) = object_at(&self.source.join(prefix).join(leaf), 2 * MAX_BLOB as u64)? else {
            return Ok(None);
        };
        let dir = self.view.join(prefix);
        if let Err(error) = fs::create_dir(&dir)
            && error.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(error.into());
        }
        let link = dir.join(leaf);
        symlink(pinned(&file), &link)?;
        Ok(Some(LooseObject { link, _file: file }))
    }

    pub(super) fn has_commit(&self, id: Oid) -> Result<bool> {
        let _file = self.pin(id)?;
        let found = self.repository.odb()?.read_header(id);
        Ok(found.is_ok_and(|(_, kind)| kind == ObjectType::Commit))
    }

    pub(super) fn close(self) -> Result<()> {
        drop(self.repository);
        fs::remove_dir_all(self.view)?;
        Ok(())
    }
}
