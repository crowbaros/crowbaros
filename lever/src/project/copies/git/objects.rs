use super::super::{MAX_BYTES, open_folder};
use super::source::{GitSource, object_at};
use super::{File, Progress, Result, failure, pinned};
use crate::project::entries::changed;
use git2::{ErrorClass, ErrorCode, ObjectType, Odb, Oid, Repository};
use std::collections::BTreeSet;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

pub(super) struct Objects {
    source: PathBuf,
    view: PathBuf,
    packs: BTreeSet<OsString>,
    _files: Vec<File>,
    pub(super) repository: Repository,
}

pub(super) struct LooseObject {
    link: PathBuf,
    file: File,
}

impl LooseObject {
    pub(super) fn bytes(&self) -> Result<u64> {
        Ok(self.file.metadata()?.len())
    }
}

impl Drop for LooseObject {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.link);
    }
}

pub(super) fn is_missing(error: &git2::Error) -> bool {
    (error.code(), error.class()) == (ErrorCode::NotFound, ErrorClass::Odb)
}

fn pack_limit(name: &OsString) -> Option<u64> {
    match Path::new(name).extension()?.to_str()? {
        "idx" => Some(128 * 1024 * 1024),
        "pack" => Some(MAX_BYTES),
        _ => None,
    }
}

fn pack_names(source: &Path) -> Result<BTreeSet<OsString>> {
    let dir = match open_folder(&source.join("pack")) {
        Ok(dir) => dir,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(BTreeSet::new()),
        Err(error) => return Err(error.into()),
    };
    let mut names = BTreeSet::new();
    for (n, entry) in fs::read_dir(pinned(&dir))?.enumerate() {
        if n >= 512 || names.len() >= 128 {
            return Err(failure(
                "This repository has too many Git pack files. Repack it before copying.",
            ));
        }
        names.extend(Some(entry?.file_name()).filter(|name| pack_limit(name).is_some()));
    }
    Ok(names)
}

fn link_packs(
    source: &Path,
    names: &BTreeSet<OsString>,
    view: &Path,
    check: impl Fn() -> Result<()>,
) -> Result<Vec<File>> {
    fs::create_dir(view)?;
    let mut files = Vec::new();
    for name in names {
        check()?;
        let limit = pack_limit(name).unwrap_or_default();
        let file = object_at(&source.join("pack").join(name), limit)?.ok_or_else(changed)?;
        symlink(pinned(&file), view.join(name))?;
        files.push(file);
    }
    Ok(files)
}

impl Objects {
    pub(super) fn open(git: &GitSource, dest: &File, name: &str, progress: &Progress<'_>) -> Result<Self> {
        let source = git.common.join("objects");
        let view = pinned(dest).join(".git").join(name);
        Self::view(source, view, || progress.check())
    }

    pub(super) fn view(source: PathBuf, view: PathBuf, check: impl Fn() -> Result<()>) -> Result<Self> {
        fs::create_dir(&view)?;
        let packs = pack_names(&source)?;
        let files = link_packs(&source, &packs, &view.join("pack"), check)?;
        let db = Odb::new()?;
        db.add_disk_alternate(view.to_str().ok_or_else(|| failure("Missing Git working folder."))?)?;
        Ok(Self {
            source,
            view,
            packs,
            _files: files,
            repository: Repository::from_odb(db)?,
        })
    }

    pub(super) fn pin(&self, id: Oid) -> Result<Option<LooseObject>> {
        let name = id.to_string();
        let (prefix, leaf) = name.split_at(2);
        let Some(file) = object_at(&self.source.join(prefix).join(leaf), MAX_BYTES)? else {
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
        Ok(Some(LooseObject { link, file }))
    }

    fn is_repacked(&self) -> Result<bool> {
        Ok(pack_names(&self.source)? != self.packs)
    }

    pub(super) fn found<T>(&self, read: std::result::Result<T, git2::Error>) -> Result<T> {
        match read {
            Err(error) if is_missing(&error) && self.is_repacked()? => Err(changed()),
            read => Ok(read?),
        }
    }

    pub(super) fn has_commit(&self, id: Oid) -> Result<bool> {
        let _file = self.pin(id)?;
        let found = self.repository.odb()?.read_header(id);
        if found.is_err() && self.is_repacked()? {
            return Err(changed());
        }
        Ok(found.is_ok_and(|(_, kind)| kind == ObjectType::Commit))
    }

    pub(super) fn close(self) -> Result<()> {
        drop(self.repository);
        fs::remove_dir_all(self.view)?;
        Ok(())
    }
}
