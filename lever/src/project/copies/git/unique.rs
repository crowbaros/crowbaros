mod filtered;

use super::super::{CopyStart, Ignores, MAX_DEPTH, MAX_ENTRIES, MAX_PATH, ProjectCopy, Visited, open_folder};
use super::objects::Objects;
use super::source::{self, MAX_INDEX, MAX_REFS};
use super::{MAX_METADATA, Oid, Path, PathBuf, Result, failure, pinned};
use crate::project::entries::{IGNORE_BYTES, changed};
use git2::{Index, ObjectType, Reference};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::ops::Bound::{Included, Unbounded};
use std::os::unix::ffi::OsStrExt;
use std::time::Instant;

pub(in super::super) const CHECK_GIT: &str =
    "Lever couldn’t check all the Git work. Check the repository and try again.";
pub(in super::super) const OTHER_GIT_WORK: &str =
    "A Git worktree or submodule depends on this copy. Move that work before removing it.";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in super::super) struct Version {
    pub(in super::super) id: Oid,
    pub(in super::super) mode: u32,
}

type Files = BTreeMap<PathBuf, Version>;

#[derive(Default)]
pub(in super::super) struct Tracked {
    paths: BTreeSet<PathBuf>,
    visited: Visited,
    commits: Option<(PathBuf, [Option<Oid>; 2])>,
    pub(in super::super) ignores: Ignores,
}

impl Tracked {
    fn index_entry(&mut self, raw: &[u8]) -> Result<()> {
        let path = path_for(raw)?;
        self.visited.visit(path)?;
        if !self.paths.insert(path.to_owned()) {
            return Err(invalid());
        }
        Ok(())
    }

    fn includes(&self, path: &Path) -> bool {
        self.paths
            .range::<Path, _>((Included(path), Unbounded))
            .next()
            .is_some_and(|p| p.starts_with(path))
    }

    pub(in super::super) fn at_or_below(&mut self, path: &Path, until: Instant) -> Result<bool> {
        if self.includes(path) {
            return Ok(true);
        }
        let Some((root, commits)) = self.commits.take() else {
            return Ok(false);
        };
        let temp = tempfile::tempdir()?;
        let own = Repository::open(&root, temp.path().join("copy"), true, until)?;
        for id in commits.into_iter().flatten().collect::<BTreeSet<_>>() {
            own.visit_files(id, |name, _| {
                if !self.paths.contains(&name) {
                    self.visited.visit(&name)?;
                    self.paths.insert(name);
                }
                Ok(())
            })?;
        }
        Ok(self.includes(path))
    }
}

pub(in super::super) fn version(
    root: &Path,
    git: &super::CopyGit,
    starting: bool,
    mut tracked: Option<&mut Tracked>,
    until: Instant,
) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let admin = root.join(".git");
    let head = source::reference(&admin, &format!("refs/heads/{}", git.branch))?;
    let start = source::reference(&admin, "refs/lever-start")?;
    if start.map(|id| id.to_string()).as_ref() != git.start_revision.as_ref().or(git.base_revision.as_ref())
        || starting && head.map(|id| id.to_string()) != git.base_revision
        || source::file_at(&admin.join("index.lock"), MAX_INDEX)?.is_some()
    {
        return Err(changed());
    }
    let mut digest = Sha256::new();
    digest.update([u8::from(head.is_some())]);
    if let Some(head) = head {
        digest.update(head.as_bytes());
    }
    let file = source::file_at(&admin.join("index"), MAX_INDEX)?.ok_or_else(source::bad_git)?;
    let index = Index::open(&pinned(&file))?;
    if index.has_conflicts() || index.len() > MAX_ENTRIES {
        return Err(source::bad_git());
    }
    for item in index.iter() {
        if Instant::now() >= until {
            return Err(changed());
        }
        if let Some(tracked) = &mut tracked {
            tracked.index_entry(&item.path)?;
        }
        digest.update(item.path);
        digest.update([0]);
        digest.update(item.id.as_bytes());
        digest.update(item.mode.to_le_bytes());
        digest.update(item.flags.to_le_bytes());
        digest.update(item.flags_extended.to_le_bytes());
    }
    let rules =
        source::without_own_rules(&source::read(&admin.join("info/exclude"), IGNORE_BYTES)?.unwrap_or_default());
    if let Some(tracked) = tracked {
        tracked.commits = Some((root.to_owned(), [head, start]));
        tracked.ignores.add(Path::new(""), &rules)?;
    }
    digest.update(Sha256::digest(rules.as_bytes()));
    Ok(digest.finalize().into())
}

#[derive(Default)]
pub(in super::super) struct GitWork {
    pub(in super::super) commits: BTreeSet<Oid>,
    pub(in super::super) tracked: BTreeSet<PathBuf>,
    head: Files,
    index: Files,
    original: Files,
    start: Files,
}

struct Repository {
    admin: PathBuf,
    common: PathBuf,
    head: Option<Oid>,
    objects: Objects,
    until: Instant,
}

fn invalid() -> super::ProjectError {
    failure(CHECK_GIT)
}

fn check(until: Instant) -> Result<()> {
    if Instant::now() >= until {
        return Err(invalid());
    }
    Ok(())
}

fn path_for(path: &[u8]) -> Result<&Path> {
    if path.len() > MAX_PATH || path.split(|c| *c == b'/').any(|p| matches!(p, b"" | b"." | b"..")) {
        return Err(invalid());
    }
    Ok(Path::new(OsStr::from_bytes(path)))
}

fn entries(path: &Path) -> Result<Vec<std::fs::DirEntry>> {
    let dir = open_folder(path)?;
    let entries = std::fs::read_dir(pinned(&dir))?
        .take(MAX_ENTRIES + 1)
        .collect::<std::io::Result<Vec<_>>>()?;
    if entries.len() > MAX_ENTRIES {
        return Err(invalid());
    }
    Ok(entries)
}

impl Repository {
    fn open(root: &Path, view: PathBuf, own: bool, until: Instant) -> Result<Self> {
        if own {
            open_folder(&root.join(".git"))?;
        }
        let (admin, common) = source::directories(root)?.ok_or_else(invalid)?;
        if source::file_at(&common.join("objects/info/alternates"), 4096)?.is_some()
            || source::file_at(&admin.join("index.lock"), MAX_INDEX)?.is_some()
            || source::file_at(&admin.join("HEAD.lock"), MAX_REFS)?.is_some()
            || source::file_at(&common.join("packed-refs.lock"), MAX_REFS)?.is_some()
            || source::file_at(&common.join("shallow.lock"), MAX_REFS)?.is_some()
        {
            return Err(invalid());
        }
        let (_, head) = source::selection(&admin, &common, &CopyStart::Current)?;
        let objects = Objects::view(common.join("objects"), view, || check(until))?;
        Ok(Self {
            admin,
            common,
            head,
            objects,
            until,
        })
    }

    fn index(&self) -> Result<Files> {
        let mut files = Files::new();
        let Some(file) = source::file_at(&self.admin.join("index"), MAX_INDEX)? else {
            if self.head.is_some() {
                return Err(invalid());
            }
            return Ok(files);
        };
        let index = Index::open(&pinned(&file))?;
        if index.has_conflicts() || index.len() > MAX_ENTRIES {
            return Err(invalid());
        }
        for item in index.iter() {
            let path = path_for(&item.path)?;
            let version = Version {
                id: item.id,
                mode: item.mode,
            };
            if files.insert(path.to_owned(), version).is_some() {
                return Err(invalid());
            }
        }
        Ok(files)
    }

    fn kind(&self, id: Oid) -> Result<ObjectType> {
        let (bytes, kind) = self.objects.repository.odb()?.read_header(id)?;
        if kind != ObjectType::Blob && bytes > MAX_METADATA {
            return Err(invalid());
        }
        Ok(kind)
    }

    fn tree_at(&self, id: Oid, path: &Path) -> Result<git2::Tree<'_>> {
        check(self.until)?;
        if path.components().count() > MAX_DEPTH || path.as_os_str().len() > MAX_PATH {
            return Err(invalid());
        }
        let _pin = self.objects.pin(id)?;
        if self.kind(id)? != ObjectType::Tree {
            return Err(invalid());
        }
        Ok(self.objects.repository.find_tree(id)?)
    }

    fn tree(
        &self,
        id: Oid,
        path: &Path,
        visit: &mut impl FnMut(PathBuf, Version) -> Result<()>,
        left: &mut usize,
    ) -> Result<()> {
        let tree = self.tree_at(id, path)?;
        for entry in &tree {
            check(self.until)?;
            *left = left.checked_sub(1).ok_or_else(invalid)?;
            let name = path_for(entry.name_bytes())?;
            let path = path.join(name);
            if entry.kind() == Some(ObjectType::Tree) {
                self.tree(entry.id(), &path, visit, left)?;
            } else {
                let version = Version {
                    id: entry.id(),
                    mode: entry.filemode_raw() as u32,
                };
                visit(path, version)?;
            }
        }
        Ok(())
    }

    fn visit_files(&self, id: Oid, mut visit: impl FnMut(PathBuf, Version) -> Result<()>) -> Result<()> {
        let _pin = self.objects.pin(id)?;
        if self.kind(id)? != ObjectType::Commit {
            return Err(invalid());
        }
        let tree = self.objects.repository.find_commit(id)?.tree_id();
        self.tree(tree, Path::new(""), &mut visit, &mut { MAX_ENTRIES })
    }

    fn files(&self, commit: Option<Oid>) -> Result<Files> {
        let mut files = Files::new();
        if let Some(id) = commit {
            self.visit_files(id, |path, version| {
                if files.insert(path, version).is_some() {
                    return Err(invalid());
                }
                Ok(())
            })?;
        }
        Ok(files)
    }

    fn commits(&self, automatic: bool) -> Result<BTreeSet<Oid>> {
        let mut objects = BTreeSet::new();
        self.objects.repository.odb()?.foreach(|id| {
            objects.insert(*id);
            objects.len() <= MAX_ENTRIES
        })?;
        let folder = self.common.join("objects");
        for entry in entries(&folder)? {
            let prefix = entry.file_name();
            if prefix.len() != 2 || !prefix.as_bytes().iter().all(u8::is_ascii_hexdigit) {
                continue;
            }
            check(self.until)?;
            for entry in entries(&folder.join(&prefix))? {
                let leaf = entry.file_name();
                if leaf.len() == 38 {
                    let name = format!("{}{}", prefix.to_string_lossy(), leaf.to_string_lossy());
                    objects.insert(source::oid(&name)?);
                }
                if objects.len() > MAX_ENTRIES {
                    return Err(invalid());
                }
            }
        }
        let mut commits = BTreeSet::new();
        for id in objects {
            check(self.until)?;
            let _pin = self.objects.pin(id)?;
            match self.kind(id)? {
                ObjectType::Tag if automatic => return Err(invalid()),
                ObjectType::Commit => {
                    commits.insert(id);
                }
                _ => {}
            }
        }
        if self.head.is_some_and(|id| !commits.contains(&id)) {
            return Err(invalid());
        }
        Ok(commits)
    }

    fn references(&self, mut visit: impl FnMut(&str, Option<Oid>) -> Result<()>) -> Result<()> {
        let mut dirs = vec![self.common.join("refs")];
        let mut left = MAX_ENTRIES;
        while let Some(dir) = dirs.pop() {
            check(self.until)?;
            if dir.components().count() > self.common.components().count() + MAX_DEPTH {
                return Err(invalid());
            }
            for entry in entries(&dir)? {
                left = left.checked_sub(1).ok_or_else(invalid)?;
                let path = dir.join(entry.file_name());
                if entry.file_type()?.is_dir() {
                    dirs.push(path);
                } else {
                    let name = path
                        .strip_prefix(&self.common)
                        .ok()
                        .and_then(Path::to_str)
                        .ok_or_else(invalid)?;
                    if !Reference::is_valid_name(name) {
                        return Err(invalid());
                    }
                    let value = source::line(&path)?;
                    let id = (!value.starts_with("ref: ")).then(|| source::oid(&value)).transpose()?;
                    visit(name, id)?;
                }
            }
        }
        if let Some(packed) = source::read(&self.common.join("packed-refs"), MAX_REFS)? {
            for line in packed.lines().filter(|line| !line.starts_with(['#', '^'])) {
                let (value, name) = line.split_once(' ').ok_or_else(invalid)?;
                if !name.starts_with("refs/") || !Reference::is_valid_name(name) {
                    return Err(invalid());
                }
                if source::file_at(&self.common.join(path_for(name.as_bytes())?), MAX_REFS)?.is_none() {
                    visit(name, Some(source::oid(value)?))?;
                }
            }
        }
        Ok(())
    }

    fn check_copy_references(&self, git: &super::CopyGit) -> Result<()> {
        let branch = format!("refs/heads/{}", git.branch);
        self.references(|name, id| {
            let expected = match name {
                "refs/lever-start" => git.start_revision.as_ref().or(git.base_revision.as_ref()),
                "refs/lever-base" => git.compared.as_ref().map(|base| &base.revision),
                "refs/lever-previous" => git.previous_revision.as_ref(),
                _ if name == branch => git.base_revision.as_ref(),
                _ => None,
            };
            if id.ok_or_else(invalid)?.to_string() != *expected.ok_or_else(invalid)? {
                return Err(invalid());
            }
            Ok(())
        })
    }

    fn reachable(&self, commits: &BTreeSet<Oid>) -> Result<BTreeSet<Oid>> {
        let mut sought = BTreeSet::new();
        for &id in commits {
            check(self.until)?;
            if self.objects.has_commit(id)? {
                sought.insert(id);
            }
        }
        let mut found = BTreeSet::new();
        if sought.is_empty() {
            return Ok(found);
        }
        let shallow = source::read(&self.common.join("shallow"), MAX_REFS)?
            .unwrap_or_default()
            .lines()
            .map(source::oid)
            .collect::<Result<BTreeSet<_>>>()?;
        let mut refs = Vec::new();
        self.references(|_, id| {
            refs.extend(id);
            Ok(())
        })?;
        refs.extend(self.head);
        let mut seen = BTreeSet::new();
        while let Some(id) = refs.pop() {
            if !seen.insert(id) {
                continue;
            }
            if sought.remove(&id) {
                found.insert(id);
                if sought.is_empty() {
                    break;
                }
            }
            check(self.until)?;
            if seen.len() > MAX_ENTRIES {
                break;
            }
            let _pin = self.objects.pin(id)?;
            let repo = &self.objects.repository;
            match self.kind(id)? {
                ObjectType::Commit if !shallow.contains(&id) => refs.extend(repo.find_commit(id)?.parent_ids()),
                ObjectType::Tag => refs.push(repo.find_tag(id)?.target_id()),
                _ => {}
            }
        }
        Ok(found)
    }
}

pub(in crate::project) fn read_start(
    copy: &ProjectCopy,
    revision: &str,
    until: Instant,
    mut record: impl FnMut(PathBuf, bool, &[u8]),
) -> Result<()> {
    let temp = tempfile::tempdir()?;
    let own = Repository::open(Path::new(&copy.working.path), temp.path().join("copy"), true, until)?;
    let files = own.files(Some(source::oid(revision)?))?;
    let mut remaining = 48 * 1024 * 1024usize;
    if files.len() > 16_384 {
        return Err(invalid());
    }
    for (path, file) in files {
        check(until)?;
        if !matches!(file.mode, 0o100644 | 0o100755)
            || path
                .components()
                .any(|part| super::excluded_name(Path::new(part.as_os_str())).is_some())
            || copy
                .requested_exclusions
                .iter()
                .any(|excluded| path.starts_with(excluded))
        {
            continue;
        }
        let _pin = own.objects.pin(file.id)?;
        let repo = &own.objects.repository;
        let (size, kind) = repo.odb()?.read_header(file.id)?;
        if kind != ObjectType::Blob || size > 16 * 1024 * 1024 {
            return Err(invalid());
        }
        remaining = remaining.checked_sub(size).ok_or_else(invalid)?;
        let blob = repo.find_blob(file.id)?;
        if blob.content().len() != size {
            return Err(invalid());
        }
        record(path, file.mode == 0o100755, blob.content());
    }
    Ok(())
}

impl GitWork {
    pub(in super::super) fn read(
        copy: &ProjectCopy,
        working: &Path,
        ignores: &mut Ignores,
        until: Instant,
        automatic: bool,
    ) -> Result<Self> {
        let git = copy.git.as_ref().ok_or_else(invalid)?;
        let temp = tempfile::tempdir()?;
        let own = Repository::open(working, temp.path().join("copy"), true, until)?;
        let source = Repository::open(Path::new(&copy.source.path), temp.path().join("project"), false, until)?;
        if let Some(rules) = source::read(&own.common.join("info/exclude"), IGNORE_BYTES)? {
            ignores.add(Path::new(""), &source::without_own_rules(&rules))?;
        }
        if automatic {
            own.check_copy_references(git)?;
        }
        let mut commits = own.commits(automatic)?;
        let base = git.base_revision.as_deref().map(source::oid).transpose()?;
        let start = git
            .start_revision
            .as_deref()
            .map(source::oid)
            .transpose()?
            .filter(|id| commits.contains(id));
        if let Some(start) = start {
            commits.remove(&start);
        }
        let mut compare = commits.clone();
        let mut filtered = BTreeMap::new();
        for (original, version) in git
            .source_revision
            .as_ref()
            .zip(git.base_revision.as_ref())
            .into_iter()
            .chain(git.compared.iter().map(|c| (&c.source_revision, &c.revision)))
        {
            if original != version {
                let original = source::oid(original)?;
                compare.insert(original);
                filtered.insert(source::oid(version)?, original);
            }
        }
        for &id in &commits {
            if let std::collections::btree_map::Entry::Vacant(entry) = filtered.entry(id)
                && let Some(original) = own.filtered_from(id, &source, &copy.requested_exclusions)?
            {
                compare.insert(original);
                entry.insert(original);
            }
        }
        let reachable = source.reachable(&compare)?;
        commits.retain(|id| {
            !reachable.contains(id) && !filtered.get(id).is_some_and(|original| reachable.contains(original))
        });
        let head = own.files(own.head)?;
        let index = own.index()?;
        let original = source.index()?;
        let mut initial = own.files(start)?;
        if start.is_some() && start != base {
            let base = own.files(base)?;
            initial.retain(|path, value| base.get(path) != Some(value));
        }
        let tracked = index.keys().chain(head.keys()).chain(initial.keys()).cloned().collect();
        Ok(Self {
            head,
            index,
            original,
            commits,
            tracked,
            start: initial,
        })
    }

    pub(in super::super) fn differs(&mut self, path: &Path, file: Option<Version>, source: Option<Version>) -> bool {
        self.tracked.remove(path);
        let head = self.head.get(path).copied();
        let index = self.index.get(path).copied();
        let original = self.original.get(path).copied();
        let new = |value: Option<Version>| value != source && (value.is_none() || value != original);
        (index != head && index != original && new(index))
            || (file != index && file != head && new(file))
            || (file.is_none() && head.is_some() && source.is_some())
            || self.start.get(path).is_some_and(|&version| new(Some(version)))
    }
}
