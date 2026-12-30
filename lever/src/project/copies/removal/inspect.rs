use super::super::git::{GitWork, Version};
use super::super::{Ignores, MAX_FILE, stage::pinned, verify};
use super::inventory::{Inventory, MAX_FILES};
use super::{CHANGED, CopyWork, DIRECTORY, File, Path, ProjectCopy, Result, UNCHECKED, failure, identity, under};
use crate::project::entries::unchanged;
use crowbar_protocol::lever::CopyFolder;
use git2::{ObjectType, Oid};
use rustix::fs::{AtFlags, Dir, FileType, OFlags, Stat, statat};
use rustix::io::Errno;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::ffi::{OsStr, OsString};
use std::io::Read;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::time::Instant;

const EXAMPLES: usize = 6;
const GIT_FILE_NAMES: usize = 128;
const LIBGIT2_HOOK_SAMPLE: &str = "d125ec83f4f222dd5c1f0b2b1c96e974825077be";
const UPDATE: &str = ".git/lever-update";
const INSPECT: OFlags = OFlags::PATH.union(OFlags::CLOEXEC).union(OFlags::NOFOLLOW);
pub(super) const DEPTH: usize = 128;

pub(super) struct Measured {
    pub(super) bytes: u64,
    pub(super) work: CopyWork,
    pub(super) seal: String,
    pub(super) inventory: Inventory,
    pub(super) git: GitReview,
}

pub(in crate::project) type GitFiles = BTreeMap<String, String>;

#[derive(Clone, Debug)]
pub(super) struct GitReview {
    pub(super) original: Option<GitFiles>,
    pub(super) files: GitFiles,
    pub(super) named_hooks: BTreeSet<String>,
}

#[derive(Default)]
struct Worktrees {
    registry: bool,
    entry: bool,
}

fn git_entry(dir: &File, name: impl AsRef<OsStr>) -> Result<Option<Stat>> {
    match statat(dir, name.as_ref(), AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => Ok(Some(stat)),
        Err(Errno::NOENT) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn reference_named_commondir(dir: &File) -> Result<bool> {
    let file = under(dir, Path::new("commondir"), INSPECT)?;
    let before = file.metadata()?;
    if !before.is_file() || before.len() > 4096 {
        return Ok(false);
    }
    let mut contents = Vec::new();
    File::open(pinned(&file))?
        .take(before.len() + 1)
        .read_to_end(&mut contents)?;
    unchanged(&file, &before)?;
    if contents.len() as u64 != before.len() || contents.contains(&0) {
        return Ok(false);
    }
    let Some(line) = contents.strip_suffix(b"\n") else {
        return Ok(false);
    };
    if line.last().is_some_and(u8::is_ascii_whitespace) {
        return Ok(false);
    }
    let id = line.split(u8::is_ascii_whitespace).next().unwrap_or_default();
    if !matches!(id.len(), 40 | 64) || !id.iter().all(u8::is_ascii_hexdigit) {
        return Ok(false);
    }
    let first = line.split(|&b| b == b'/').next().unwrap_or_default();
    Ok(first.len() <= 255 && git_entry(dir, OsStr::from_bytes(first))?.is_none())
}

fn registry(dir: &File, at: &Path) -> Result<Option<u64>> {
    let Some(worktrees) = git_entry(dir, "worktrees")? else {
        return Ok(None);
    };
    if !at.ends_with(".git") {
        for name in ["objects", "refs"] {
            let kind = git_entry(dir, name)?.map(|stat| FileType::from_raw_mode(stat.st_mode));
            if !matches!(kind, Some(FileType::Directory | FileType::Symlink)) {
                return Ok(None);
            }
        }
    }
    Ok(Some(worktrees.st_ino))
}

struct Walk<'a> {
    occupied: Option<&'a HashSet<(u64, u64)>>,
    until: Instant,
    remaining: usize,
    bytes: u64,
    links: HashSet<(u64, u64)>,
    edits: u64,
    paths: Vec<String>,
    seal: Sha256,
    inventory: Inventory,
    git_start: Option<GitFiles>,
    git_files: BTreeMap<String, Inventory>,
    named_hooks: BTreeSet<String>,
    ignores: Ignores,
    git: Option<GitWork>,
    source: File,
}

fn version(file: &File) -> Result<Version> {
    let meta = file.metadata()?;
    if !meta.is_file() || meta.len() > MAX_FILE {
        return Err(failure(UNCHECKED));
    }
    let id = Oid::hash_file(ObjectType::Blob, pinned(file))?;
    unchanged(file, &meta)?;
    let mode = if meta.mode() & 0o100 == 0 { 0o100644 } else { 0o100755 };
    Ok(Version { id, mode })
}

fn named(path: &Path) -> String {
    let name = path.as_os_str().as_encoded_bytes().escape_ascii().to_string();
    if name.len() > 200 {
        format!("{}…{}", &name[..96], &name[name.len() - 96..])
    } else {
        name
    }
}

fn source_file(source: &File, path: &Path) -> Result<Option<Version>> {
    match under(source, path, INSPECT) {
        Ok(file) if file.metadata()?.is_file() => version(&file).map(Some),
        Ok(_) | Err(Errno::NOENT | Errno::NOTDIR | Errno::LOOP) => Ok(None),
        Err(_) => Err(failure(UNCHECKED)),
    }
}

impl Walk<'_> {
    fn new(source: File, inventory: Inventory, until: Instant) -> Self {
        Self {
            occupied: None,
            source,
            until,
            remaining: MAX_FILES,
            bytes: 0,
            links: HashSet::new(),
            edits: 0,
            paths: Vec::new(),
            seal: Sha256::new(),
            inventory,
            git_start: None,
            git_files: BTreeMap::new(),
            named_hooks: BTreeSet::new(),
            git: None,
            ignores: Ignores::default(),
        }
    }

    fn remember(&mut self, path: &Path) {
        self.edits += 1;
        self.seal.update(b"edit");
        self.seal.update(path.as_os_str().as_bytes());
        if self.git.is_some() && path.starts_with(".git/hooks") {
            let name = named(path);
            if self.named_hooks.len() < EXAMPLES
                || self.git_start.as_ref().is_some_and(|start| start.contains_key(&name))
            {
                self.named_hooks.insert(name);
            }
        } else if self.paths.len() < EXAMPLES {
            self.paths.push(named(path));
        }
    }

    fn record_git(&mut self, path: &Path, stat: &Stat, counted: bool) {
        if !path.starts_with(".git") || path == Path::new(".git/index") {
            return;
        }
        let name = if path.starts_with(".git/objects") {
            ".git/objects".to_string()
        } else if counted {
            return;
        } else {
            let name = named(path);
            if self.git_files.len() < GIT_FILE_NAMES
                || self.git_start.as_ref().is_some_and(|start| start.contains_key(&name))
            {
                name
            } else {
                ".git".to_string()
            }
        };
        self.git_files.entry(name).or_default().record_file(path, stat);
    }

    fn charge(&mut self, path: &Path, stat: &Stat) {
        if stat.st_nlink <= 1 || self.links.insert((stat.st_dev, stat.st_ino)) {
            self.bytes = self.bytes.saturating_add((stat.st_blocks as u64).saturating_mul(512));
        }
        let name = path.as_os_str().as_bytes();
        self.seal.update(name.len().to_le_bytes());
        self.seal.update(name);
        self.seal.update(stat.st_ino.to_le_bytes());
        self.seal.update(stat.st_mode.to_le_bytes());
        self.seal.update(stat.st_size.to_le_bytes());
        self.seal.update(stat.st_ctime.to_le_bytes());
        self.seal.update(stat.st_ctime_nsec.to_le_bytes());
    }

    fn check_file(&mut self, parent: &File, name: &OsStr, stat: &Stat, path: &Path) -> Result<()> {
        if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile {
            if let Some(git) = &mut self.git {
                git.tracked.remove(path);
            }
            self.remember(path);
            return Ok(());
        }
        let file = under(parent, Path::new(name), INSPECT)?;
        let meta = file.metadata()?;
        if meta.ino() != stat.st_ino || meta.dev() != stat.st_dev {
            return Err(failure(CHANGED));
        }
        let current = version(&file)?;
        self.seal.update(current.id.as_bytes());
        if self.git.is_some()
            && path == Path::new(".git/hooks/README.sample")
            && current.id.to_string() == LIBGIT2_HOOK_SAMPLE
        {
            return Ok(());
        }
        let source = source_file(&self.source, path)?;
        let unique = match &mut self.git {
            Some(git) => git.differs(path, Some(current), source),
            None => Some(current) != source,
        };
        if unique {
            self.remember(path);
        }
        Ok(())
    }

    fn names(&mut self, dir: &File) -> Result<Vec<OsString>> {
        let mut names = Vec::new();
        for entry in Dir::read_from(dir)? {
            let entry = entry?;
            let name = OsStr::from_bytes(entry.file_name().to_bytes());
            if name == "." || name == ".." {
                continue;
            }
            self.remaining = self.remaining.checked_sub(1).ok_or_else(|| failure(UNCHECKED))?;
            names.push(name.to_owned());
        }
        names.sort_unstable();
        Ok(names)
    }

    fn needed_by_git(&self, path: &Path) -> bool {
        path.ends_with(".git/worktrees")
            || path.ends_with(".git/modules")
                && !path
                    .ancestors()
                    .skip(2)
                    .any(|p| !p.as_os_str().is_empty() && self.ignores.matched(p, true))
    }

    fn folder(&mut self, dir: &File, at: &Path, hidden: bool, worktrees: Worktrees) -> Result<()> {
        if at.components().count() > DEPTH || Instant::now() >= self.until {
            return Err(failure(UNCHECKED));
        }
        let before = dir.metadata()?;
        if self
            .occupied
            .is_some_and(|folders| folders.contains(&(before.dev(), before.ino())))
        {
            return Err(failure(super::IN_USE));
        }
        let level = self.ignores.stack.len();
        if self.git.is_some() && !hidden {
            self.ignores.read(dir, at)?;
        }
        let names = self.names(dir)?;
        let registered = worktrees.entry
            && git_entry(dir, "commondir")?.is_some()
            && (git_entry(dir, "gitdir")?.is_some() || git_entry(dir, "HEAD")?.is_some())
            && !reference_named_commondir(dir)?;
        if registered || !names.is_empty() && self.needed_by_git(at) {
            return Err(failure(super::OTHER_GIT_WORK));
        }
        let registry = registry(dir, at)?;
        for name in names {
            if Instant::now() >= self.until {
                return Err(failure(UNCHECKED));
            }
            let path = at.join(&name);
            if path == Path::new(UPDATE) {
                return Err(failure(super::REVIEW_BACKUP));
            }
            let stat = statat(dir, name.as_os_str(), AtFlags::SYMLINK_NOFOLLOW)?;
            self.charge(&path, &stat);
            let kind = FileType::from_raw_mode(stat.st_mode);
            let folder = kind == FileType::Directory;
            let child = Worktrees {
                registry: registry == Some(stat.st_ino),
                entry: worktrees.registry,
            };
            if (child.entry || child.registry) && kind == FileType::Symlink {
                return Err(failure(super::OTHER_GIT_WORK));
            }
            let git_meta = self.git.is_some() && path.starts_with(".git");
            let hook =
                git_meta && path.starts_with(".git/hooks") && matches!(kind, FileType::RegularFile | FileType::Symlink);
            if git_meta && !hook && !matches!(kind, FileType::RegularFile | FileType::Directory) {
                return Err(failure(UNCHECKED));
            }
            let ignored = hidden || git_meta || self.ignores.matched(&path, folder);
            if folder {
                let sub = under(dir, Path::new(&name), DIRECTORY)?;
                if sub.metadata()?.ino() != stat.st_ino {
                    return Err(failure(CHANGED));
                }
                self.inventory.add(&path, &stat, Some(&identity(&sub)?))?;
                self.folder(&sub, &path, ignored, child)?;
            } else {
                self.inventory.add(&path, &stat, None)?;
                let edits = self.edits;
                if hook || !ignored || self.git.as_ref().is_some_and(|git| git.tracked.contains(&path)) {
                    self.check_file(dir, &name, &stat, &path)?;
                }
                if kind == FileType::RegularFile {
                    self.record_git(&path, &stat, self.edits != edits);
                }
            }
        }
        self.ignores.stack.truncate(level);
        unchanged(dir, &before)
    }

    fn missing(&mut self) -> Result<()> {
        let paths = self
            .git
            .as_mut()
            .map_or_else(BTreeSet::new, |git| std::mem::take(&mut git.tracked));
        for path in paths {
            let source = source_file(&self.source, &path)?;
            if self.git.as_mut().is_some_and(|git| git.differs(&path, None, source)) {
                self.remember(&path);
            }
        }
        Ok(())
    }

    fn finish(mut self) -> Measured {
        let ids = self.git.map_or_else(BTreeSet::new, |git| git.commits);
        for id in &ids {
            self.seal.update(id.as_bytes());
        }
        let work = if ids.is_empty() && self.edits == 0 {
            CopyWork::Clean
        } else {
            CopyWork::Unique {
                edits: self.edits,
                paths: examples(&self.named_hooks, &self.paths),
                commits: ids.len() as u64,
                revisions: ids.iter().take(EXAMPLES).map(ToString::to_string).collect(),
            }
        };
        Measured {
            bytes: self.bytes,
            work,
            seal: format!("{:x}.{}", self.seal.finalize(), self.inventory.digest()),
            inventory: self.inventory,
            git: GitReview {
                original: self.git_start,
                files: self
                    .git_files
                    .into_iter()
                    .map(|(path, files)| (path, files.digest()))
                    .collect(),
                named_hooks: self.named_hooks,
            },
        }
    }
}

pub(super) fn examples(git: &BTreeSet<String>, paths: &[String]) -> Vec<String> {
    git.iter()
        .take(EXAMPLES / 2)
        .chain(paths.iter().filter(|path| !git.contains(*path)))
        .chain(git.iter().skip(EXAMPLES / 2))
        .take(EXAMPLES)
        .cloned()
        .collect()
}

pub(in crate::project) fn git_files(folder: &CopyFolder) -> Result<GitFiles> {
    let root = verify(folder)?;
    let git = under(&root, Path::new(".git"), DIRECTORY)?;
    let mut walk = Walk::new(root, Inventory::default(), Instant::now() + super::super::TIME_LIMIT);
    walk.folder(&git, Path::new(".git"), true, Worktrees::default())?;
    Ok(walk.finish().git.files)
}

pub(super) fn measure(
    copy: &ProjectCopy,
    dir: &File,
    working: &Path,
    until: Instant,
    inventory: Inventory,
    check: &super::Check,
    git_start: Option<GitFiles>,
) -> Result<Measured> {
    match under(dir, Path::new(UPDATE), INSPECT) {
        Ok(_) => return Err(failure(super::REVIEW_BACKUP)),
        Err(Errno::NOENT | Errno::NOTDIR) => {}
        Err(_) => return Err(failure(UNCHECKED)),
    }
    let mut walk = Walk::new(verify(&copy.source)?, inventory, until);
    walk.occupied = Some(check.occupied.as_ref().map_err(|_| failure(UNCHECKED))?);
    walk.git_start = git_start;
    walk.git = copy
        .git
        .as_ref()
        .map(|_| GitWork::read(copy, working, &mut walk.ignores, until, check.automatic))
        .transpose()?;
    walk.bytes = dir.metadata()?.blocks().saturating_mul(512);
    walk.seal.update(copy.working.identity.as_bytes());
    walk.folder(dir, Path::new(""), false, Worktrees::default())?;
    walk.missing()?;
    verify(&copy.source)?;
    if identity(&super::super::open_folder(working)?)? != copy.working.identity {
        return Err(failure(CHANGED));
    }
    Ok(walk.finish())
}
