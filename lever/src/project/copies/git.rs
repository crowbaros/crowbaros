mod objects;
pub(super) mod review;
mod source;
mod start;
mod unique;

use super::{
    Committed, CopyExclusion, CopySource, CopyStart, File, MAX_BLOB, Path, PathBuf, Progress, ProjectError, Result,
    below, excluded_name, failure, files, invalid, saved, seen, settings, shown, stage::pinned,
};
use crowbar_protocol::lever::{ComparedCommit, CopyGit};
use git2::{
    Index, IndexEntry, IndexEntryExtendedFlag, IndexTime, ObjectType, Odb, Oid, Repository, RepositoryInitOptions,
    Signature,
};
use objects::{LooseObject, Objects};
use source::GitSource;
pub(super) use source::verify_branch;
pub(in crate::project) use source::{info_exclude, starts};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fs::Metadata;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
pub(in crate::project) use unique::read_start;
pub(super) use unique::{CHECK_GIT, GitWork, OTHER_GIT_WORK, Tracked, Version, version};

const NO_SPACE_LEFT: &str = "No space left on device";
pub(super) const MAX_METADATA: usize = 8 * 1024 * 1024;
const MAX_TREES: u64 = 32 * 1024 * 1024;
const EMPTY_BLOB: &str = "e69de29bb2d1d6434b8b29ae775ad8c2e48c5391";

pub(in crate::project) fn head(root: &Path) -> Result<Option<String>> {
    use sha2::{Digest, Sha256};
    let Some((admin, common)) = source::directories(root)? else {
        return Ok(None);
    };
    let (branch, revision) = source::selection(&admin, &common, &CopyStart::Current)?;
    if source::file_at(&admin.join("index.lock"), source::MAX_INDEX)?.is_some()
        || source::file_at(&admin.join("HEAD.lock"), source::MAX_REFS)?.is_some()
    {
        return Err(failure(
            "Git is updating this folder. Wait for it to finish and compare again.",
        ));
    }
    let mut hash = Sha256::new();
    hash.update(format!("{branch:?} {revision:?}"));
    if let Some(file) = source::file_at(&admin.join("index"), source::MAX_INDEX)? {
        let index = Index::open(&pinned(&file))?;
        if index.has_conflicts() {
            return Err(failure(
                "Resolve the Git conflicts before bringing changes into this folder.",
            ));
        }
        for entry in index.iter() {
            hash.update(entry.path.len().to_le_bytes());
            hash.update(&entry.path);
            hash.update(entry.id.as_bytes());
            hash.update(entry.mode.to_le_bytes());
            hash.update(entry.flags.to_le_bytes());
            hash.update(entry.flags_extended.to_le_bytes());
        }
    } else if revision.is_some() {
        return Err(failure(
            "The current Git index is missing. Check this folder and compare again.",
        ));
    }
    Ok(Some(format!("{:x}", hash.finalize())))
}

pub(in crate::project) fn tracked(root: &Path) -> Result<BTreeSet<PathBuf>> {
    let Some((admin, _)) = source::directories(root)? else {
        return Ok(BTreeSet::new());
    };
    let Some(file) = source::file_at(&admin.join("index"), source::MAX_INDEX)? else {
        return Ok(BTreeSet::new());
    };
    let index = Index::open(&pinned(&file))?;
    Ok(index
        .iter()
        .filter(|entry| matches!(entry.mode, 0o100644 | 0o100755))
        .map(|entry| PathBuf::from(OsStr::from_bytes(&entry.path)))
        .collect())
}

impl From<git2::Error> for ProjectError {
    fn from(error: git2::Error) -> Self {
        if error.message().ends_with(NO_SPACE_LEFT) {
            return std::io::Error::from(std::io::ErrorKind::StorageFull).into();
        }
        if objects::is_missing(&error) {
            return failure(
                "This repository does not have every file of that Git revision. Fetch them or choose another one.",
            );
        }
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

pub(super) struct Indexed {
    id: Oid,
    stamp: Option<(IndexTime, IndexTime, u32, u32)>,
}

impl Indexed {
    fn new(item: &IndexEntry, written: Option<(i64, i64)>) -> Self {
        let time = (i64::from(item.mtime.seconds()), i64::from(item.mtime.nanoseconds()));
        let sized = item.file_size != 0 || item.id.to_string() == EMPTY_BLOB;
        let settled = sized && written.is_some_and(|written| time < written);
        Self {
            id: item.id,
            stamp: settled.then_some((item.mtime, item.ctime, item.file_size, item.ino)),
        }
    }

    pub(super) fn unedited(&self, meta: &Metadata) -> Option<Oid> {
        let time = |seconds: i64, nanoseconds: i64| IndexTime::new(seconds as i32, nanoseconds as u32);
        let now = (
            time(meta.mtime(), meta.mtime_nsec()),
            time(meta.ctime(), meta.ctime_nsec()),
            meta.len() as u32,
            meta.ino() as u32,
        );
        (self.stamp == Some(now)).then_some(self.id)
    }
}

fn too_large(path: &Path, size: usize) -> ProjectError {
    let tenths = (size as u128 * 10).div_ceil(1024 * 1024);
    failure(&format!(
        "{} is {}.{} MiB. A copy can have committed files of up to {} MiB. Work in the project’s folder, or ask the Agent for a copy without this file.",
        shown(path).unwrap_or("A committed file"),
        tenths / 10,
        tenths % 10,
        MAX_BLOB / (1024 * 1024)
    ))
}

fn damaged(id: Oid) -> ProjectError {
    failure(&format!(
        "The Git object {id} is damaged: its file is far larger than what it holds. Check the repository with git fsck."
    ))
}

fn check_object(
    id: Oid,
    (size, kind): (usize, ObjectType),
    expected: ObjectType,
    loose: Option<&LooseObject>,
) -> Result<u64> {
    let limit = if expected == ObjectType::Blob {
        MAX_BLOB
    } else {
        MAX_METADATA
    };
    if size > limit || kind != expected {
        return Err(failure(
            "This project needs a Git object of an unexpected type or size.",
        ));
    }
    if let Some(loose) = loose
        && loose.bytes()? > 2 * limit as u64
    {
        return Err(damaged(id));
    }
    Ok(size as u64)
}

struct Snapshot<'a> {
    source: &'a Objects,
    from: Odb<'a>,
    to: Odb<'a>,
    index: Index,
    remaining_metadata: u64,
    is_start: bool,
    crlf: BTreeMap<Oid, start::LineEnds>,
}

struct Based {
    id: Oid,
    shallow: bool,
}

fn filtered_details(commit: &git2::Commit<'_>) -> Result<(Signature<'static>, String)> {
    let author = Signature::new("Lever", "lever@example.org", &commit.time())?;
    Ok((author, format!("Project copy of {} with exclusions", commit.id())))
}

impl<'a> Snapshot<'a> {
    fn new(source: &'a Objects, dest: &'a Repository, index: Index, is_start: bool) -> Result<Self> {
        Ok(Self {
            source,
            from: source.repository.odb()?,
            to: dest.odb()?,
            index,
            remaining_metadata: MAX_TREES,
            is_start,
            crlf: BTreeMap::new(),
        })
    }

    fn metadata(&mut self, id: Oid, kind: ObjectType, loose: Option<&LooseObject>) -> Result<()> {
        let bytes = check_object(id, self.source.found(self.from.read_header(id))?, kind, loose)?;
        self.remaining_metadata = self
            .remaining_metadata
            .checked_sub(bytes)
            .ok_or_else(|| failure("This Git revision has too much metadata to copy."))?;
        Ok(())
    }

    fn file(
        &mut self,
        progress: &mut Progress<'_>,
        path: &Path,
        id: Oid,
        mode: u32,
        output: Option<&File>,
    ) -> Result<bool> {
        match mode {
            0o100644 | 0o100755 => {}
            0o120000 => {
                progress.skip(path, CopyExclusion::Link);
                return Ok(false);
            }
            0o160000 => {
                progress.submodules.insert(path.to_owned());
                progress.skip(path, CopyExclusion::Submodule);
                return Ok(false);
            }
            _ => return Err(failure("Unsupported Git file type. Check the source before copying.")),
        }
        if output.is_some() || !self.to.exists(id) {
            let loose = self.source.pin(id)?;
            let header = self.source.found(self.from.read_header(id))?;
            if header.0 > MAX_BLOB && header.1 == ObjectType::Blob {
                return Err(too_large(path, header.0));
            }
            let size = check_object(id, header, ObjectType::Blob, loose.as_ref())?;
            progress.charge(size)?;
            let object = self.source.found(self.from.read(id))?;
            if object.len() as u64 != size || self.to.write(ObjectType::Blob, object.data())? != id {
                return Err(failure("A Git file changed during the copy."));
            }
            if progress.task.is_some()
                && let Some(ends) = start::LineEnds::of(object.data())
            {
                self.crlf.insert(id, ends);
            }
            if let Some(dir) = output {
                files::write_file(progress, path, dir, mode == 0o100755, (id, object.data()))?;
            }
        }
        self.index.add(&entry(path, id, mode))?;
        Ok(true)
    }

    fn tree(
        &mut self,
        progress: &mut Progress<'_>,
        id: Oid,
        relative: &Path,
        output: Option<&File>,
        sensitive: bool,
    ) -> Result<()> {
        let loose = self.source.pin(id)?;
        self.metadata(id, ObjectType::Tree, loose.as_ref())?;
        let tree = self.source.found(self.source.repository.find_tree(id))?;
        for item in &tree {
            let name = item.name_bytes();
            if matches!(name, b"" | b"." | b"..") || name.contains(&b'/') {
                return Err(bad_name());
            }
            let name = OsStr::from_bytes(name);
            let path = relative.join(name);
            progress.visit(&path)?;
            if let Some(why) = progress.left_out(&path) {
                progress.skip(&path, why);
                continue;
            }
            let sensitive = sensitive || excluded_name(&path) == Some(CopyExclusion::Sensitive);
            if item.kind() == Some(ObjectType::Tree) {
                let dir = output.map(|dir| files::new_folder(dir, name)).transpose()?;
                self.tree(progress, item.id(), &path, dir.as_ref(), sensitive)?;
            } else {
                let mode = item.filemode_raw() as u32;
                let output = output.filter(|_| !progress.is_setting(&path));
                if self.file(progress, &path, item.id(), mode, output)? && self.is_start && sensitive {
                    let executable = mode == 0o100755;
                    let id = item.id();
                    progress.committed.insert(path, Committed { id, executable });
                }
            }
        }
        Ok(())
    }

    fn base(
        &mut self,
        progress: &mut Progress<'_>,
        dest: &Repository,
        id: Oid,
        output: Option<&File>,
    ) -> Result<Based> {
        let loose = self.source.pin(id)?;
        self.metadata(id, ObjectType::Commit, loose.as_ref())?;
        let commit = self.source.found(self.source.repository.find_commit(id))?;
        self.tree(progress, commit.tree_id(), Path::new(""), output, false)?;
        let tree = self.index.write_tree_to(dest)?;
        if tree == commit.tree_id() {
            let object = self.source.found(self.from.read(id))?;
            if self.to.write(ObjectType::Commit, object.data())? != id {
                return Err(failure("The Git commit did not match the selected revision."));
            }
            Ok(Based {
                id,
                shallow: commit.parent_count() > 0,
            })
        } else {
            let (author, message) = filtered_details(&commit)?;
            Ok(Based {
                id: dest.commit(None, &author, &author, &message, &dest.find_tree(tree)?, &[])?,
                shallow: false,
            })
        }
    }

    fn staged(&mut self, progress: &mut Progress<'_>, index: &Index, written: Option<(i64, i64)>) -> Result<()> {
        self.index.clear()?;
        progress.submodules.clear();
        let committed = std::mem::take(&mut progress.committed);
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
            let mut prefix = PathBuf::new();
            let mut sensitive = None;
            if path.components().any(|part| {
                prefix.push(part);
                if sensitive.is_none() && excluded_name(&prefix) == Some(CopyExclusion::Sensitive) {
                    sensitive = Some(prefix.clone());
                }
                let why = progress.left_out(&prefix);
                why.inspect(|why| progress.skip(&prefix, *why)).is_some()
            }) {
                continue;
            }
            match (sensitive, committed.get(path)) {
                (Some(_), Some(saved)) => {
                    let (id, executable) = (saved.id, saved.executable);
                    let mode = if executable { 0o100755 } else { 0o100644 };
                    if (item.id, item.mode) != (id, mode) {
                        progress.skip(path, CopyExclusion::SensitiveEdit);
                    }
                    self.index.add(&entry(path, id, mode))?;
                    progress.committed.insert(path.to_owned(), Committed { id, executable });
                }
                (Some(top), None) if matches!(item.mode, 0o100644 | 0o100755) => {
                    let partly = below(&committed, &top, rustix::fs::FileType::Directory);
                    progress.skip(if partly { path } else { &top }, CopyExclusion::Sensitive);
                    continue;
                }
                _ => {
                    if !self.file(progress, path, item.id, item.mode, None)? {
                        continue;
                    }
                }
            }
            progress
                .tracked
                .insert(path.to_owned(), Some(Indexed::new(&item, written)));
        }
        Ok(())
    }
}

fn compared(
    source: &CopySource,
    objects: &Objects,
    dest: (&File, &Repository),
    id: &str,
    progress: &mut Progress<'_>,
) -> Result<Option<(ComparedCommit, Based)>> {
    let Some(wanted) = &progress.request.compare_with else {
        return Ok(None);
    };
    let (dest, repository) = dest;
    let commit = source::oid(wanted)?;
    let mut project = None;
    if !objects.has_commit(commit)? && source.managed.is_some() {
        let start = CopyStart::Revision(wanted.clone());
        let path = Path::new(&source.project.path);
        if let Ok(Some(git)) = GitSource::open(path, &start, &format!("lever/{id}"), progress) {
            project = Some(Objects::open(&git, dest, "lever-project", progress)?);
        }
    }
    let from = project.as_ref().unwrap_or(objects);
    if !from.has_commit(commit)? {
        let project = if source.managed.is_some() {
            " or its project"
        } else {
            ""
        };
        return Err(invalid(&format!(
            "Commit {} is not in {}{project}. Fetch it or leave out compare_with.",
            &wanted[..12],
            shown(Path::new(&source.read().path)).unwrap_or("this folder")
        )));
    }
    let left_out = std::mem::take(&mut progress.excluded);
    let submodules = std::mem::take(&mut progress.submodules);
    let visited = std::mem::take(&mut progress.visited);
    let based = Snapshot::new(from, repository, Index::new()?, false)?.base(progress, repository, commit, None)?;
    progress.excluded = left_out;
    progress.submodules = submodules;
    progress.visited = visited;
    repository.reference("refs/lever-base", based.id, false, "commit to compare with")?;
    if let Some(project) = project {
        project.close()?;
    }
    let compared = ComparedCommit {
        source_revision: commit.to_string(),
        revision: based.id.to_string(),
    };
    Ok(Some((compared, based)))
}

fn write_shallow(repository: &Repository, commits: &[Option<&Based>]) -> Result<()> {
    let ids: BTreeSet<_> = commits.iter().flatten().filter(|c| c.shallow).map(|c| c.id).collect();
    if !ids.is_empty() {
        let lines: String = ids.iter().map(|id| format!("{id}\n")).collect();
        std::fs::write(repository.path().join("shallow"), lines)?;
    }
    Ok(())
}

fn bad_name() -> ProjectError {
    failure("The Git revision contains an invalid path.")
}

fn saved_commit(repository: &Repository, reference: &str, progress: &Progress<'_>) -> Result<Oid> {
    let mut index = repository.index()?;
    for file in &progress.written {
        progress.check()?;
        let mode = if file.executable { 0o100755 } else { 0o100644 };
        index.add(&entry(&file.path, file.known.ok_or_else(bad_name)?, mode))?;
    }
    index.write()?;
    let tree = repository.find_tree(index.write_tree()?)?;
    let author = Signature::now("Lever", "lever@example.org")?;
    let commit = repository.commit(
        Some(reference),
        &author,
        &author,
        "The files this copy started with",
        &tree,
        &[],
    )?;
    if progress.task.is_some() {
        repository.reference("refs/lever-start", commit, false, "start of the copy")?;
    }
    Ok(commit)
}

fn saved_index(git: &GitSource, progress: &mut Progress<'_>) -> Result<Option<Index>> {
    let index = git.index(progress)?;
    if let Some(index) = &index {
        for item in index.iter() {
            let path = Path::new(OsStr::from_bytes(&item.path));
            progress.visit(path)?;
            if item.mode == 0o160000 {
                progress.submodules.insert(path.to_owned());
            } else if matches!(item.mode, 0o100644 | 0o100755) {
                progress.tracked.insert(path.to_owned(), None);
            }
        }
    }
    Ok(index)
}

pub(super) fn saved_source(path: &Path, branch: &str, progress: &mut Progress<'_>) -> Result<()> {
    let git = GitSource::open(path, &progress.request.start, branch, progress)?.ok_or_else(saved::unavailable)?;
    progress
        .watch
        .as_mut()
        .ok_or_else(saved::unavailable)?
        .repository(&git.admin, &git.common)?;
    if !matches!(source::directories(path), Ok(Some((admin, common))) if admin == git.admin && common == git.common) {
        return Err(super::super::entries::changed());
    }
    progress.has_own_git = true;
    saved_index(&git, progress)?;
    Ok(())
}

pub(super) fn prepare(
    root: &File,
    source: &CopySource,
    settings: &settings::Settings,
    dest: &File,
    id: &str,
    progress: &mut Progress<'_>,
) -> Result<Option<CopyGit>> {
    let request = progress.request;
    let path = Path::new(&source.read().path);
    let branch = request.branch.clone().unwrap_or_else(|| format!("lever/{id}"));
    let Some(git) = GitSource::open(path, &request.start, &branch, progress)? else {
        if request.branch.is_some()
            || request.compare_with.is_some()
            || !matches!(request.start, CopyStart::Current | CopyStart::RecoveryPoint(_))
        {
            return Err(invalid(
                "Git choices require a repository root. Choose current work or a recovery point for an ordinary folder.",
            ));
        }
        return Ok(None);
    };
    progress.has_own_git = true;
    let reference = format!("refs/heads/{branch}");
    let mut options = RepositoryInitOptions::new();
    options
        .no_reinit(true)
        .external_template(false)
        .initial_head(&reference)?
        .mkdir(false)
        .mkpath(false);
    let repository = Repository::init_opts(pinned(dest), &options)?;
    progress.ignores_modes = git.ignores_modes();
    if progress.ignores_modes {
        repository.config()?.set_bool("core.filemode", false)?;
    }
    if matches!(request.start, CopyStart::RecoveryPoint(_)) {
        let index = saved_index(&git, progress)?;
        saved::write(source, root, dest, Some(&repository), progress)?;
        let info = repository.path().join("info");
        std::fs::create_dir_all(&info)?;
        if progress.task.is_some() {
            std::fs::write(
                info.join("exclude"),
                progress.info_exclude.as_deref().unwrap_or_default(),
            )?;
        }
        std::fs::write(
            info.join("attributes"),
            "* -text !eol !working-tree-encoding -ident -filter\n",
        )?;
        let commit = saved_commit(&repository, &reference, progress)?;
        git.recheck(path, &branch, index.as_ref(), progress)?;
        if progress.info_exclude != git.exclude()? || progress.ignores_modes != git.ignores_modes() {
            return Err(super::super::entries::changed());
        }
        return Ok(Some(CopyGit {
            branch,
            source_branch: None,
            source_revision: None,
            base_revision: Some(commit.to_string()),
            previous_revision: None,
            start_revision: Some(commit.to_string()),
            compared: None,
        }));
    }
    if progress.task.is_some() {
        start::keep_rules(&repository, &git, &request.start)?;
    }
    let objects = Objects::open(&git, dest, "lever-source", progress)?;
    let mut snapshot = Snapshot::new(&objects, &repository, repository.index()?, true)?;
    let current = request.start == CopyStart::Current;
    let base = if let Some(revision) = git.revision {
        let base = snapshot.base(progress, &repository, revision, (!current).then_some(dest))?;
        repository.reference(&reference, base.id, false, "project copy")?;
        Some(base)
    } else {
        None
    };
    let mut index = None;
    if current {
        index = git.index(progress)?;
        if let Some(index) = &index {
            snapshot.staged(progress, index, git.written())?;
        }
        files::copy_current(root, dest, Some(&snapshot.to), progress)?;
    } else {
        if let Some(task) = &source.task
            && !settings.followed(task).is_empty()
        {
            git.follow_index(progress, |path| settings.follow(path, task))?;
        }
        settings::copy(settings, root, dest, progress)?;
    }
    snapshot.index.write()?;
    let compared = compared(source, &objects, (dest, &repository), id, progress)?;
    let start_revision = if progress.task.is_some() {
        let tip = base.as_ref().map(|base| base.id);
        let start = start::save(&repository, &snapshot.index, &snapshot.crlf, tip, progress)?;
        (Some(start) != tip).then(|| start.to_string())
    } else {
        None
    };
    write_shallow(&repository, &[base.as_ref(), compared.as_ref().map(|(_, based)| based)])?;
    drop(snapshot);
    objects.close()?;
    git.recheck(path, &branch, index.as_ref(), progress)?;
    seen::confirm(root, progress)?;
    Ok(Some(CopyGit {
        branch,
        source_branch: git.branch,
        source_revision: git.revision.map(|oid| oid.to_string()),
        base_revision: base.map(|base| base.id.to_string()),
        previous_revision: None,
        start_revision,
        compared: compared.map(|(commit, _)| commit),
    }))
}

#[cfg(test)]
mod tests {
    use super::super::tests::repository::{git, put};
    use super::super::tests::{Fixture, request};
    use super::super::{TIME_LIMIT, open_folder};
    use super::*;
    use std::time::Instant;

    #[test]
    fn objects_that_git_packs_while_they_are_read_are_a_change_and_missing_ones_are_not() {
        let fixture = Fixture::repository();
        let source = &fixture.source;
        put(source, "note", "note");
        let head = Oid::from_str(&fixture.commit("first")).unwrap();
        let asked = request();
        let reads = |name: &str, during: &dyn Fn()| {
            let mut progress = Progress::new(&asked, None, &fixture.cancel, Instant::now() + TIME_LIMIT);
            let place = fixture.source.with_file_name(name);
            let dest = Repository::init(&place).unwrap();
            let folder = open_folder(&place).unwrap();
            let from = GitSource::open(source, &asked.start, "try", &progress)
                .unwrap()
                .unwrap();
            let objects = Objects::open(&from, &folder, "lever-source", &progress).unwrap();
            during();
            let has = objects.has_commit(head);
            let mut snapshot = Snapshot::new(&objects, &dest, Index::new().unwrap(), true).unwrap();
            let based = snapshot.base(&mut progress, &dest, head, None).map(|based| based.id);
            (has, based)
        };
        assert_eq!(reads("loose", &|| {}), (Ok(true), Ok(head)));
        let (has, based) = reads("packing", &|| drop(git(source, &["gc", "-q", "--prune=now"])));
        assert!(matches!(has, Err(ProjectError::SourceChanged(_))), "{has:?}");
        assert!(matches!(based, Err(ProjectError::SourceChanged(_))), "{based:?}");
        let repack = || {
            git(source, &["commit", "-q", "--allow-empty", "-m", "next"]);
            git(source, &["gc", "-q", "--prune=now"]);
        };
        assert_eq!(reads("packed", &repack), (Ok(true), Ok(head)));
        for entry in std::fs::read_dir(source.join(".git/objects/pack")).unwrap() {
            std::fs::remove_file(entry.unwrap().path()).unwrap();
        }
        let (has, based) = reads("missing", &|| {});
        assert_eq!(has, Ok(false));
        let error = based.unwrap_err();
        assert!(error.message().contains("does not have every file"), "{error:?}");
    }

    #[test]
    fn only_a_file_older_than_the_index_with_the_same_size_and_times_is_unedited() {
        let path = std::env::temp_dir().join(format!("lever-index-{}", crate::sys::random_hex(8)));
        std::fs::write(&path, "text").unwrap();
        let meta = path.metadata().unwrap();
        std::fs::remove_file(&path).unwrap();
        let id = Oid::from_str("0123456789012345678901234567890123456789").unwrap();
        let (seconds, nanoseconds) = (meta.mtime(), meta.mtime_nsec());
        let mut item = entry(Path::new("page"), id, 0o100644);
        item.mtime = IndexTime::new(seconds as i32, nanoseconds as u32);
        item.ctime = IndexTime::new(meta.ctime() as i32, meta.ctime_nsec() as u32);
        item.file_size = 4;
        item.ino = meta.ino() as u32;
        let later = Some((seconds + 1, 0));
        assert_eq!(Indexed::new(&item, later).unedited(&meta), Some(id));
        for written in [None, Some((seconds, nanoseconds)), Some((seconds - 1, nanoseconds))] {
            assert_eq!(Indexed::new(&item, written).unedited(&meta), None);
        }
        let changes: [fn(&mut IndexEntry); 5] = [
            |item| item.mtime = IndexTime::new(1, 0),
            |item| item.ctime = IndexTime::new(1, 0),
            |item| item.file_size = 5,
            |item| item.file_size = 0,
            |item| item.ino = item.ino.wrapping_add(1),
        ];
        for change in changes {
            let mut other = entry(Path::new("page"), id, 0o100644);
            (other.mtime, other.ctime, other.file_size, other.ino) = (item.mtime, item.ctime, item.file_size, item.ino);
            change(&mut other);
            assert_eq!(Indexed::new(&other, later).unedited(&meta), None);
        }
    }
}
