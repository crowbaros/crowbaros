mod source;

use super::{
    CopyExclusion, CopyStart, File, Path, Progress, ProjectError, Result, failure, files, invalid, stage::pinned,
};
use crowbar_protocol::lever::CopyGit;
use git2::{
    Index, IndexEntry, IndexEntryExtendedFlag, IndexTime, ObjectType, Odb, Oid, Repository, RepositoryInitOptions,
    Signature,
};
use source::GitSource;
use std::ffi::OsStr;
use std::io::Write;
use std::os::unix::ffi::OsStrExt;

const MAX_BLOB: usize = 64 * 1024 * 1024;
const MAX_METADATA: usize = 8 * 1024 * 1024;

impl From<git2::Error> for ProjectError {
    fn from(_: git2::Error) -> Self {
        failure("Could not prepare that Git revision. Check the local commit, index and available space.")
    }
}

fn entry(path: &Path, id: Oid, mode: u32) -> IndexEntry {
    IndexEntry {
        ctime: IndexTime::new(0, 0),
        mtime: IndexTime::new(0, 0),
        dev: 0,
        ino: 0,
        mode,
        uid: 0,
        gid: 0,
        file_size: 0,
        id,
        flags: 0,
        flags_extended: 0,
        path: path.as_os_str().as_bytes().to_vec(),
    }
}

fn check_object(odb: &Odb<'_>, id: Oid, expected: ObjectType) -> Result<u64> {
    let (size, kind) = odb.read_header(id)?;
    let limit = if expected == ObjectType::Blob {
        MAX_BLOB
    } else {
        MAX_METADATA
    };
    if size > limit || kind != expected {
        return Err(failure(
            "This project needs a Git object of an unexpected type or size. Git files must fit in 64 MiB.",
        ));
    }
    Ok(size as u64)
}

struct Snapshot<'a> {
    source: &'a Repository,
    from: Odb<'a>,
    to: Odb<'a>,
    index: Index,
}

impl Snapshot<'_> {
    fn file(
        &mut self,
        progress: &mut Progress<'_>,
        path: &Path,
        id: Oid,
        mode: u32,
        output: Option<&File>,
    ) -> Result<()> {
        match mode {
            0o100644 | 0o100755 => {}
            0o120000 => {
                progress.skip(path, CopyExclusion::Link);
                return Ok(());
            }
            0o160000 => {
                progress.submodules.insert(path.to_owned());
                progress.skip(path, CopyExclusion::Submodule);
                return Ok(());
            }
            _ => return Err(failure("Unsupported Git file type. Check the source before copying.")),
        }
        if output.is_some() || !self.to.exists(id) {
            let size = check_object(&self.from, id, ObjectType::Blob)?;
            progress.charge(size)?;
            let object = self.from.read(id)?;
            if object.len() as u64 != size || self.to.write(ObjectType::Blob, object.data())? != id {
                return Err(failure("A Git file changed during the copy."));
            }
            if let Some(dir) = output {
                progress.charge(size)?;
                let name = path.file_name().ok_or_else(bad_name)?;
                let mut dest = files::new_file(dir, name, mode == 0o100755)?;
                dest.write_all(object.data())?;
                dest.sync_data()?;
                progress.bytes += size;
                progress.files += 1;
            }
        }
        self.index.add(&entry(path, id, mode))?;
        Ok(())
    }

    fn tree(&mut self, progress: &mut Progress<'_>, id: Oid, relative: &Path, output: Option<&File>) -> Result<()> {
        check_object(&self.from, id, ObjectType::Tree)?;
        let tree = self.source.find_tree(id)?;
        for item in &tree {
            let name = item.name_bytes();
            if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') {
                return Err(bad_name());
            }
            let name = OsStr::from_bytes(name);
            let path = relative.join(name);
            progress.visit(&path)?;
            if progress.excluded(&path) {
                continue;
            }
            if item.filemode_raw() == 0o040000 {
                let dir = output.map(|dir| files::new_folder(dir, name)).transpose()?;
                self.tree(progress, item.id(), &path, dir.as_ref())?;
                if let Some(dir) = dir {
                    dir.sync_all()?;
                }
            } else {
                self.file(progress, &path, item.id(), item.filemode_raw() as u32, output)?;
            }
        }
        Ok(())
    }

    fn base(&mut self, progress: &mut Progress<'_>, dest: &Repository, id: Oid, output: Option<&File>) -> Result<Oid> {
        check_object(&self.from, id, ObjectType::Commit)?;
        let commit = self.source.find_commit(id)?;
        self.tree(progress, commit.tree_id(), Path::new(""), output)?;
        let tree = self.index.write_tree_to(dest)?;
        if tree == commit.tree_id() {
            let object = self.from.read(id)?;
            if self.to.write(ObjectType::Commit, object.data())? != id {
                return Err(failure("The Git commit did not match the selected revision."));
            }
            if commit.parent_count() > 0 {
                let mut shallow = std::fs::File::create_new(dest.path().join("shallow"))?;
                writeln!(shallow, "{id}")?;
                shallow.sync_data()?;
            }
            Ok(id)
        } else {
            let author = Signature::new("Lever", "lever@example.org", &commit.time())?;
            let message = format!("Project copy of {id} with exclusions");
            Ok(dest.commit(None, &author, &author, &message, &dest.find_tree(tree)?, &[])?)
        }
    }

    fn staged(&mut self, progress: &mut Progress<'_>, index: &Index) -> Result<()> {
        self.index.clear()?;
        for item in index.iter() {
            let flags = IndexEntryExtendedFlag::from_bits_retain(item.flags_extended);
            if flags.is_skip_worktree() || flags.is_intent_to_add() {
                return Err(failure(
                    "This index has sparse or intent-to-add entries. Choose a clean revision or finish staging the changes.",
                ));
            }
            if item
                .path
                .split(|c| *c == b'/')
                .any(|part| matches!(part, b"" | b"." | b".."))
            {
                return Err(bad_name());
            }
            let path = Path::new(OsStr::from_bytes(&item.path));
            progress.visit(path)?;
            if !progress.excluded(path) {
                self.file(progress, path, item.id, item.mode, None)?;
                for parent in path.ancestors() {
                    if !progress.tracked.insert(parent.to_owned()) {
                        break;
                    }
                }
            }
        }
        Ok(())
    }
}

fn bad_name() -> ProjectError {
    failure("The Git revision contains an invalid path.")
}

pub(super) fn prepare(
    root: &File,
    path: &Path,
    dest: &File,
    id: &str,
    progress: &mut Progress<'_>,
) -> Result<Option<CopyGit>> {
    let request = progress.request;
    let branch = request.branch.clone().unwrap_or_else(|| format!("lever/{id}"));
    let Some(source) = GitSource::open(path, &request.start, &branch)? else {
        if request.branch.is_some() || request.start != CopyStart::Current {
            return Err(invalid(
                "Git choices require a repository root. Choose current work for an ordinary folder.",
            ));
        }
        return Ok(None);
    };
    let reference = format!("refs/heads/{branch}");
    let mut options = RepositoryInitOptions::new();
    options
        .no_reinit(true)
        .external_template(false)
        .initial_head(&reference)
        .mkdir(false)
        .mkpath(false);
    let repository = Repository::init_opts(pinned(dest), &options)?;
    let mut snapshot = Snapshot {
        source: &source.repository,
        from: source.repository.odb()?,
        to: repository.odb()?,
        index: repository.index()?,
    };
    let current = request.start == CopyStart::Current;
    let base = if let Some(revision) = source.revision {
        let base = snapshot.base(progress, &repository, revision, (!current).then_some(dest))?;
        repository.reference(&reference, base, false, "project copy")?;
        Some(base.to_string())
    } else {
        None
    };
    if current {
        if let Some((_file, index)) = source.index(progress)? {
            snapshot.staged(progress, &index)?;
        }
        files::copy_current(root, dest, progress)?;
    }
    snapshot.index.write()?;
    source.recheck(path, &request.start, &branch)?;
    Ok(Some(CopyGit {
        branch,
        source_branch: source.branch,
        source_revision: source.revision.map(|oid| oid.to_string()),
        base_revision: base,
    }))
}
