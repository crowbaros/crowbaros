#[cfg(test)]
mod tests;

use super::super::stage::{DIRECTORY, pinned};
use super::super::{CopyStart, File, Path, PathBuf, Progress, Result, failure, invalid, open_folder, text};
use crate::project::entries::{IGNORE_BYTES, changed, vanished};
use crowbar_fs::{ReadError, open_regular_beneath_nofollow};
use crowbar_protocol::lever::GitStarts;
use git2::{Branch, Config, Index, IndexEntry, Oid, Reference};
use rustix::fs::{AtFlags, FileType, Mode, openat, statat};
use rustix::io::Errno;
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fs::Metadata;
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::{Duration, Instant};

const MAX_BRANCHES: usize = 4096;
const SHOWN_BRANCHES: usize = 256;
pub(super) const MAX_REFS: u64 = 8 * 1024 * 1024;
pub(super) const MAX_INDEX: u64 = 32 * 1024 * 1024;
const LOCK_WAIT: Duration = Duration::from_secs(2);
const LOCK_PAUSE: Duration = Duration::from_millis(20);
pub(super) const OWN_RULES: (&str, &str) = ("# Too large to compare: start\n", "# Too large to compare: end\n");

pub(super) struct GitSource {
    admin: PathBuf,
    pub(super) common: PathBuf,
    pub(super) branch: Option<String>,
    pub(super) revision: Option<Oid>,
    objects: File,
    index: Option<Metadata>,
}

fn bad_git() -> super::ProjectError {
    failure("Could not verify the Git metadata for this folder. Check the repository and its worktree.")
}

pub(super) fn object_at(path: &Path, limit: u64) -> Result<Option<File>> {
    let relative = path.strip_prefix("/").map_err(|_| bad_git())?;
    match open_regular_beneath_nofollow(Path::new("/"), relative, Some(limit)) {
        Ok((file, _)) => Ok(Some(file)),
        Err(ReadError::NotFound(_)) => Ok(None),
        _ => Err(bad_git()),
    }
}

pub(super) fn file_at(path: &Path, limit: u64) -> Result<Option<File>> {
    let file = object_at(path, limit)?;
    if let Some(file) = &file {
        match file.metadata()?.nlink() {
            1 => {}
            0 => return Err(changed()),
            _ => return Err(bad_git()),
        }
    }
    Ok(file)
}

pub(super) fn read(path: &Path, limit: u64) -> Result<Option<String>> {
    let Some(file) = file_at(path, limit)? else {
        return Ok(None);
    };
    let mut value = String::new();
    if file.take(limit + 1).read_to_string(&mut value)? as u64 > limit {
        return Err(bad_git());
    }
    Ok(Some(value))
}

pub(super) fn line(path: &Path) -> Result<String> {
    let raw = read(path, 4096)?.ok_or_else(bad_git)?;
    let value = raw.trim_end_matches(['\n', '\r']);
    if !text(value, 4096) {
        return Err(bad_git());
    }
    Ok(value.to_owned())
}

fn resolve(parent: &Path, path: &str) -> Result<PathBuf> {
    let joined = parent.join(path);
    let mut result = PathBuf::new();
    for c in joined.components() {
        match c {
            std::path::Component::ParentDir if result.pop() => {}
            std::path::Component::RootDir | std::path::Component::Normal(_) => result.push(c),
            _ => return Err(bad_git()),
        }
    }
    Ok(result)
}

pub(super) fn directories(root: &Path) -> Result<Option<(PathBuf, PathBuf)>> {
    let marker = root.join(".git");
    match marker.symlink_metadata() {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Ok(meta) if meta.is_dir() => {
            open_folder(&marker)?;
            if file_at(&marker.join("commondir"), 4096)?.is_some() {
                return Err(bad_git());
            }
            Ok(Some((marker.clone(), marker)))
        }
        Ok(meta) if meta.is_file() => {
            let target = line(&marker)?;
            let admin = resolve(root, target.strip_prefix("gitdir: ").ok_or_else(bad_git)?)?;
            let common = resolve(&admin, &line(&admin.join("commondir"))?)?;
            if admin.parent() != Some(common.join("worktrees").as_path())
                || resolve(&admin, &line(&admin.join("gitdir"))?)? != marker
            {
                return Err(bad_git());
            }
            Ok(Some((admin, common)))
        }
        _ => Err(bad_git()),
    }
}

pub(in crate::project) fn info_exclude(root: &Path) -> Result<Option<String>> {
    match directories(root)? {
        Some((_, common)) => read(&common.join("info/exclude"), IGNORE_BYTES),
        None => Ok(None),
    }
}

pub(in super::super) fn verify_branch(root: &Path, branch: &str) -> Result<()> {
    let marker = root.join(".git");
    let admin = open_folder(&marker)?;
    match openat(&admin, "lever-update", DIRECTORY, Mode::empty()).map(File::from) {
        Err(Errno::NOENT) => {}
        Ok(folder) if matches!(folder.try_lock(), Err(std::fs::TryLockError::WouldBlock)) => {}
        _ => return Err(invalid(super::super::INTERRUPTED_UPDATE)),
    }
    if file_at(&marker.join("commondir"), 4096)?.is_some()
        || file_at(&marker.join("objects/info/alternates"), 4096)?.is_some()
        || line(&marker.join("HEAD"))? != format!("ref: refs/heads/{branch}")
    {
        return Err(failure(
            "The copy's Git folder or branch changed. Check the copy before launching.",
        ));
    }
    Ok(())
}

pub(super) fn oid(value: &str) -> Result<Oid> {
    if value.len() != 40 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(invalid("Choose HEAD or the full SHA-1 of a local commit."));
    }
    Oid::from_str(value).map_err(|_| bad_git())
}

fn loose_reference(common: &Path, name: &str) -> Result<Option<Oid>> {
    let mut dir = open_folder(common)?;
    let mut parts = name.split('/').peekable();
    while let Some(part) = parts.next() {
        let stat = match statat(&dir, part, AtFlags::SYMLINK_NOFOLLOW) {
            Ok(stat) => stat,
            Err(Errno::NOENT) => return Ok(None),
            Err(_) => return Err(bad_git()),
        };
        match (FileType::from_raw_mode(stat.st_mode), parts.peek().is_none()) {
            (FileType::Directory, false) => {
                dir = openat(&dir, part, DIRECTORY, Mode::empty()).map_err(vanished)?.into();
            }
            (FileType::RegularFile, true) => {
                let raw = read(&common.join(name), 128)?.ok_or_else(changed)?;
                return oid(raw.trim_end()).map(Some);
            }
            (FileType::RegularFile, false) | (FileType::Directory, true) => return Ok(None),
            _ => return Err(bad_git()),
        }
    }
    Err(bad_git())
}

pub(super) fn reference(common: &Path, name: &str) -> Result<Option<Oid>> {
    if !text(name, 1024) || !Reference::is_valid_name(name) {
        return Err(invalid("Choose a valid Git branch name."));
    }
    if let Some(id) = loose_reference(common, name)? {
        return Ok(Some(id));
    }
    if let Some(packed) = read(&common.join("packed-refs"), MAX_REFS)? {
        for entry in packed.lines() {
            if let Some((id, branch)) = entry.split_once(' ')
                && branch == name
            {
                return oid(id).map(Some);
            }
        }
    }
    Ok(None)
}

pub(super) fn selection(admin: &Path, common: &Path, start: &CopyStart) -> Result<(Option<String>, Option<Oid>)> {
    let (branch, id) = match start {
        CopyStart::Revision(id) if id != "HEAD" => (None, Some(oid(id)?)),
        CopyStart::Current | CopyStart::Revision(_) => {
            let head = line(&admin.join("HEAD"))?;
            if let Some(name) = head.strip_prefix("ref: refs/heads/") {
                (Some(name.to_owned()), reference(common, &format!("refs/heads/{name}"))?)
            } else {
                (None, Some(oid(&head)?))
            }
        }
        CopyStart::Branch(name) => (Some(name.clone()), reference(common, &format!("refs/heads/{name}"))?),
        CopyStart::RemoteDefault => {
            let unavailable = || {
                failure(
                    "The last fetched origin default branch is unavailable. Update origin/HEAD or choose a local revision.",
                )
            };
            let head = line(&common.join("refs/remotes/origin/HEAD")).map_err(|_| unavailable())?;
            let target = head.strip_prefix("ref: refs/remotes/origin/").ok_or_else(unavailable)?;
            let id = reference(common, &format!("refs/remotes/origin/{target}"))?.ok_or_else(unavailable)?;
            (Some(format!("origin/{target}")), Some(id))
        }
    };
    if id.is_none() && start != &CopyStart::Current {
        return Err(invalid(
            "This branch has no local commit. Choose an available revision.",
        ));
    }
    Ok((branch, id))
}

fn loose_branches(
    folder: &Path,
    prefix: &str,
    depth: usize,
    left: &mut usize,
    found: &mut BTreeSet<String>,
) -> Result<()> {
    let opened = match open_folder(folder) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        opened => opened?,
    };
    for entry in pinned(&opened).read_dir()? {
        let entry = entry?;
        let Some(next) = left.checked_sub(1) else { break };
        *left = next;
        let Some(name) = entry.file_name().to_str().map(|name| format!("{prefix}{name}")) else {
            continue;
        };
        let kind = entry.file_type()?;
        if kind.is_file() {
            found.insert(name);
        } else if kind.is_dir() && depth > 0 {
            loose_branches(
                &folder.join(entry.file_name()),
                &format!("{name}/"),
                depth - 1,
                left,
                found,
            )?;
        }
    }
    Ok(())
}

pub(in crate::project) fn starts(root: &Path) -> Result<Option<GitStarts>> {
    let Some((admin, common)) = directories(root)? else {
        return Ok(None);
    };
    let (branch, commit) = selection(&admin, &common, &CopyStart::Current)?;
    let mut names = BTreeSet::new();
    let mut left = MAX_BRANCHES;
    loose_branches(&common.join("refs/heads"), "", 8, &mut left, &mut names)?;
    if let Some(packed) = read(&common.join("packed-refs"), MAX_REFS)? {
        names.extend(
            packed
                .lines()
                .filter_map(|line| line.split_once(" refs/heads/"))
                .map(|(_, name)| name.to_owned()),
        );
    }
    let remote_default = selection(&admin, &common, &CopyStart::RemoteDefault)
        .ok()
        .and_then(|(name, _)| name);
    Ok(Some(GitStarts {
        committed: commit.is_some(),
        branches: names
            .into_iter()
            .filter(|name| text(name, 200) && Reference::is_valid_name(&format!("refs/heads/{name}")))
            .take(SHOWN_BRANCHES)
            .collect(),
        branch,
        remote_default,
    }))
}

fn wait_for_lock(admin: &Path, progress: &Progress<'_>) -> Result<()> {
    let until = Instant::now() + LOCK_WAIT;
    loop {
        progress.check()?;
        match admin.join("index.lock").symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(error) => return Err(error.into()),
            Ok(_) if Instant::now() < until => std::thread::sleep(LOCK_PAUSE),
            Ok(_) => {
                return Err(failure(
                    "Git is updating the index. Wait for it to finish or choose a clean revision.",
                ));
            }
        }
    }
}

pub(super) fn without_own_rules(rules: &str) -> String {
    let (start, end) = OWN_RULES;
    match rules.split_once(start) {
        Some((before, rest)) => format!("{before}{}", rest.split_once(end).map_or("", |(_, after)| after)),
        None => rules.to_owned(),
    }
}

fn core_setting(config: &str, name: &str) -> Option<String> {
    let mut core = false;
    let mut found = None;
    for line in config.lines() {
        let mut line = line.trim();
        if let Some((section, rest)) = line.strip_prefix('[').and_then(|line| line.split_once(']')) {
            core = section.trim().eq_ignore_ascii_case("core");
            line = rest.trim();
        }
        let line = line.split(['#', ';']).next().unwrap_or_default();
        let (key, value) = line.split_once('=').unwrap_or((line, "true"));
        if core && key.trim().eq_ignore_ascii_case(name) {
            found = Some(value.trim().trim_matches('"').to_ascii_lowercase());
        }
    }
    found
}

type SameEntry = (Vec<u8>, Oid, u32, u16, u16);

fn entries(index: Option<&Index>) -> Vec<SameEntry> {
    let same = |item: IndexEntry| (item.path, item.id, item.mode, item.flags, item.flags_extended);
    index.into_iter().flat_map(|index| index.iter().map(same)).collect()
}

pub(in super::super) fn version(
    root: &Path,
    git: &super::CopyGit,
    starting: bool,
    mut tracked: Option<&mut super::Tracked>,
    until: Instant,
) -> Result<[u8; 32]> {
    use sha2::{Digest, Sha256};
    let admin = root.join(".git");
    let head = reference(&admin, &format!("refs/heads/{}", git.branch))?;
    let start = reference(&admin, "refs/lever-start")?;
    if start.map(|id| id.to_string()).as_ref() != git.start_revision.as_ref().or(git.base_revision.as_ref())
        || starting && head.map(|id| id.to_string()) != git.base_revision
        || file_at(&admin.join("index.lock"), MAX_INDEX)?.is_some()
    {
        return Err(changed());
    }
    let mut digest = Sha256::new();
    digest.update([u8::from(head.is_some())]);
    if let Some(head) = head {
        digest.update(head.as_bytes());
    }
    let file = file_at(&admin.join("index"), MAX_INDEX)?.ok_or_else(bad_git)?;
    let index = Index::open(&pinned(&file))?;
    if index.has_conflicts() || index.len() > super::super::MAX_ENTRIES {
        return Err(bad_git());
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
    let rules = without_own_rules(&read(&admin.join("info/exclude"), IGNORE_BYTES)?.unwrap_or_default());
    if let Some(tracked) = tracked {
        tracked.commits = Some((root.to_owned(), [head, start]));
        tracked.ignores.add(Path::new(""), &rules)?;
    }
    digest.update(Sha256::digest(rules.as_bytes()));
    Ok(digest.finalize().into())
}

impl GitSource {
    pub(super) fn open(root: &Path, start: &CopyStart, branch: &str, progress: &Progress<'_>) -> Result<Option<Self>> {
        let Some((admin, common)) = directories(root)? else {
            return Ok(None);
        };
        let (source_branch, revision) = selection(&admin, &common, start)?;
        if !Branch::name_is_valid(branch)? || branch.starts_with('-') || branch.starts_with("refs/") {
            return Err(invalid("Choose a valid name for the copy's new Git branch."));
        }
        if reference(&common, &format!("refs/heads/{branch}"))?.is_some() || source_branch.as_deref() == Some(branch) {
            return Err(invalid("This branch already exists. Choose a new name for the copy."));
        }
        let objects = open_folder(&common.join("objects"))?;
        if file_at(&common.join("objects/info/alternates"), 4096)?.is_some() {
            return Err(failure(
                "This repository uses an external Git object store. Choose a self-contained repository.",
            ));
        }
        let index = if *start == CopyStart::Current {
            wait_for_lock(&admin, progress)?;
            file_at(&admin.join("index"), MAX_INDEX)?
                .map(|file| file.metadata())
                .transpose()?
        } else {
            None
        };
        Ok(Some(Self {
            admin,
            common,
            branch: source_branch,
            revision,
            objects,
            index,
        }))
    }

    pub(super) fn exclude(&self) -> Result<Option<String>> {
        let rules = read(&self.common.join("info/exclude"), IGNORE_BYTES)?;
        Ok(rules.as_deref().map(without_own_rules))
    }

    pub(super) fn attributes(&self) -> Option<String> {
        read(&self.common.join("info/attributes"), IGNORE_BYTES).ok().flatten()
    }

    fn config(&self) -> String {
        let config = read(&self.common.join("config"), IGNORE_BYTES);
        config.ok().flatten().unwrap_or_default()
    }

    pub(super) fn ignores_modes(&self) -> bool {
        core_setting(&self.config(), "filemode").is_some_and(|value| Config::parse_bool(value).is_ok_and(|kept| !kept))
    }

    pub(super) fn line_endings(&self) -> Vec<(&'static str, String)> {
        let config = self.config();
        let known = |name: &str, value: String| match (name, value.as_str()) {
            ("autocrlf", "input") | ("eol", "lf" | "crlf" | "native") => Some(value),
            ("autocrlf", _) => Some(Config::parse_bool(value).ok()?.to_string()),
            _ => None,
        };
        [("autocrlf", "core.autocrlf"), ("eol", "core.eol")]
            .into_iter()
            .filter_map(|(name, full)| Some((full, known(name, core_setting(&config, name)?)?)))
            .collect()
    }

    pub(super) fn written(&self) -> Option<(i64, i64)> {
        self.index.as_ref().map(|meta| (meta.mtime(), meta.mtime_nsec()))
    }

    pub(super) fn index(&self, progress: &mut Progress<'_>) -> Result<Option<Index>> {
        progress.info_exclude = self.exclude()?;
        if let Some(rules) = &progress.info_exclude {
            progress.ignores.add(Path::new(""), rules)?;
        }
        self.read_index()
    }

    pub(super) fn follow_index(&self, progress: &mut Progress<'_>, wanted: impl Fn(&Path) -> bool) -> Result<()> {
        progress.info_exclude = self.exclude()?;
        let Some(file) = file_at(&self.admin.join("index"), MAX_INDEX)? else {
            return Ok(());
        };
        let Ok(index) = Index::open(&pinned(&file)) else {
            progress.knows_tracked = false;
            return Ok(());
        };
        for item in index.iter() {
            progress.check()?;
            let path = Path::new(OsStr::from_bytes(&item.path));
            if !wanted(path) {
                continue;
            }
            if item.mode == 0o160000 {
                progress.submodules.insert(path.to_owned());
            } else {
                progress.tracked.insert(path.to_owned(), None);
            }
        }
        Ok(())
    }

    fn read_index(&self) -> Result<Option<Index>> {
        let Some(file) = file_at(&self.admin.join("index"), MAX_INDEX)? else {
            if self.revision.is_some() || self.index.is_some() {
                return Err(failure(
                    "The current Git index is missing. Check the worktree or choose a clean revision.",
                ));
            }
            return Ok(None);
        };
        if self.index.as_ref().map(index_stamp) != Some(index_stamp(&file.metadata()?)) {
            return Err(changed());
        }
        let index = Index::open(&pinned(&file))?;
        if index.has_conflicts() {
            return Err(failure("Resolve the Git conflicts or choose a clean revision."));
        }
        Ok(Some(index))
    }

    pub(super) fn recheck(
        &self,
        root: &Path,
        branch: &str,
        index: Option<&Index>,
        progress: &Progress<'_>,
    ) -> Result<()> {
        let current = Self::open(root, &progress.request.start, branch, progress)?.ok_or_else(bad_git)?;
        if self.admin != current.admin
            || self.common != current.common
            || self.branch != current.branch
            || self.revision != current.revision
            || super::super::identity(&self.objects)? != super::super::identity(&current.objects)?
        {
            return Err(changed());
        }
        if self.index.as_ref().map(index_stamp) != current.index.as_ref().map(index_stamp)
            && !current
                .read_index()
                .is_ok_and(|now| entries(now.as_ref()) == entries(index))
        {
            return Err(changed());
        }
        Ok(())
    }
}

fn index_stamp(meta: &Metadata) -> (u64, u64, i64, i64, u64) {
    (meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec(), meta.len())
}
