use super::super::entries::changed;
use super::{File, Path, PathBuf, ProjectError, Result, failure, identity, open_folder, seen::Stamp, stage::pinned};
use crowbar_fs::inotify::{Event, Inotify};
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};

const BATCH_BYTES: usize = 64 * 1024;
const MAX_BATCHES: usize = 16;
const MASK: u32 = libc::IN_CREATE
    | libc::IN_DELETE
    | libc::IN_MOVED_FROM
    | libc::IN_MOVED_TO
    | libc::IN_MODIFY
    | libc::IN_ATTRIB
    | libc::IN_DELETE_SELF
    | libc::IN_MOVE_SELF;

#[derive(Default)]
struct Inputs {
    names: BTreeSet<OsString>,
    all: bool,
    selection: bool,
}

impl Inputs {
    fn changed(&self, name: &OsStr, mask: u32) -> bool {
        self.all
            || self.names.contains(name)
            || self.selection
                && (name == ".git"
                    || name == ".gitignore"
                    || mask & (libc::IN_CREATE | libc::IN_MOVED_TO) != 0
                        && matches!(name.to_str(), Some("HEAD" | "objects" | "refs")))
    }
}

#[derive(PartialEq, Eq)]
enum Resolution {
    Missing,
    NotDirectory,
    Target(Option<Stamp>),
    Directory(String),
}

fn absent(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory)
}

impl Resolution {
    fn target(path: &Path) -> io::Result<Self> {
        match path.metadata() {
            Ok(meta) => Ok(Self::Target(Some(Stamp::from(&meta)))),
            Err(error) if absent(&error) => Ok(Self::Target(None)),
            Err(error) => Err(error),
        }
    }

    fn matches(&self, path: &Path) -> bool {
        match self {
            Self::Missing => path.symlink_metadata().is_err_and(|error| absent(&error)),
            Self::NotDirectory => !path.is_dir(),
            Self::Target(_) => Self::target(path).is_ok_and(|now| now == *self),
            Self::Directory(id) => open_folder(path)
                .and_then(|dir| identity(&dir))
                .is_ok_and(|now| now == *id),
        }
    }
}

pub(super) struct RuleWatch {
    changes: Inotify,
    inputs: BTreeMap<i32, Inputs>,
    paths: BTreeMap<PathBuf, Resolution>,
}

fn failed(_: io::Error) -> ProjectError {
    failure("Lever couldn’t watch this folder for changes. Try again shortly.")
}

impl RuleWatch {
    pub(super) fn new(root: &File) -> Result<Self> {
        let mut watch = Self {
            changes: Inotify::new().map_err(failed)?,
            inputs: BTreeMap::new(),
            paths: BTreeMap::new(),
        };
        watch.ignores(root)?;
        Ok(watch)
    }

    fn folder(&mut self, dir: &File) -> Result<&mut Inputs> {
        let wd = self
            .changes
            .add_watch(&pinned(dir), MASK | libc::IN_ONLYDIR)
            .map_err(failed)?;
        Ok(self.inputs.entry(wd).or_default())
    }

    pub(super) fn named(&mut self, dir: &File, name: &OsStr) -> Result<()> {
        self.folder(dir)?.names.insert(name.to_owned());
        self.file(dir, name)
    }

    fn file(&mut self, dir: &File, name: &OsStr) -> Result<()> {
        let folder = pinned(dir);
        let path = folder.join(name);
        let meta = match path.symlink_metadata() {
            Ok(meta) => meta,
            Err(error) if absent(&error) => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        if meta.is_file() {
            self.changes
                .add_watch(&path, MASK | libc::IN_DONT_FOLLOW)
                .map_err(failed)?;
            self.remember(
                &folder.canonicalize()?.join(name),
                Resolution::Target(Some(Stamp::from(&meta))),
            )?;
        }
        Ok(())
    }

    pub(super) fn all(&mut self, dir: &File) -> Result<()> {
        self.folder(dir)?.all = true;
        Ok(())
    }

    pub(super) fn ignores(&mut self, dir: &File) -> Result<()> {
        self.folder(dir)?.selection = true;
        self.file(dir, OsStr::new(".gitignore"))?;
        self.file(dir, OsStr::new(".git"))
    }

    fn remember(&mut self, path: &Path, resolution: Resolution) -> Result<()> {
        if let Some(known) = self.paths.get(path) {
            if *known != resolution {
                return Err(changed());
            }
        } else {
            self.paths.insert(path.to_owned(), resolution);
        }
        Ok(())
    }

    pub(super) fn missing(&mut self, path: &Path) -> Result<()> {
        self.remember(path, Resolution::Missing)?;
        self.watch_path(path)
    }

    pub(super) fn skipped_link(&mut self, path: &Path) -> Result<()> {
        self.remember(path, Resolution::NotDirectory)
    }

    pub(super) fn target(&mut self, path: &Path) -> Result<()> {
        self.remember(path, Resolution::target(path)?)?;
        self.watch_path(path)
    }

    fn watch_path(&mut self, path: &Path) -> Result<()> {
        let mut parent = Path::new("/").to_owned();
        for name in path.strip_prefix("/").map_err(|_| changed())? {
            let wd = match self.changes.add_watch(&parent, MASK | libc::IN_ONLYDIR) {
                Ok(wd) => wd,
                Err(e) if absent(&e) => return Ok(()),
                Err(e) => return Err(failed(e)),
            };
            self.inputs.entry(wd).or_default().names.insert(name.to_owned());
            parent.push(name);
        }
        match self.changes.add_watch(path, MASK) {
            Ok(wd) => self.inputs.entry(wd).or_default().all = true,
            Err(e) if absent(&e) => {}
            Err(e) => return Err(failed(e)),
        }
        Ok(())
    }

    fn directory(&mut self, path: &Path, names: &[&str]) -> Result<()> {
        let dir = open_folder(path)?;
        self.remember(path, Resolution::Directory(identity(&dir)?))?;
        for name in names {
            self.named(&dir, OsStr::new(name))?;
        }
        Ok(())
    }

    pub(super) fn repository(&mut self, admin: &Path, common: &Path) -> Result<()> {
        self.directory(admin, &["index", "index.lock", "commondir", "gitdir"])?;
        self.directory(common, &["info"])?;
        match open_folder(&common.join("info")) {
            Ok(info) => self.named(&info, OsStr::new("exclude"))?,
            Err(error) if error.kind() == ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
        }
        if !matches!(admin.join("index.lock").symlink_metadata(), Err(error) if error.kind() == ErrorKind::NotFound) {
            return Err(changed());
        }
        Ok(())
    }

    fn changed(&self, event: &Event) -> bool {
        match (&event.name, self.inputs.get(&event.wd)) {
            (Some(name), Some(inputs)) => event.watch_lost() || inputs.changed(name, event.mask),
            _ => true,
        }
    }

    pub(super) fn confirm(&self, check: impl Fn() -> Result<()>) -> Result<()> {
        for (path, resolution) in &self.paths {
            check()?;
            if !resolution.matches(path) {
                return Err(changed());
            }
        }
        for _ in 0..MAX_BATCHES {
            check()?;
            let batch = self.changes.read(BATCH_BYTES);
            if batch.overflowed || batch.events.iter().any(|event| self.changed(event)) {
                return Err(changed());
            }
            if !batch.more {
                return Ok(());
            }
        }
        Err(changed())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exhausting_watches_reports_the_folder_check() {
        let error = failed(io::Error::from_raw_os_error(libc::ENOSPC));
        assert!(error.message().contains("watch this folder"));
    }
}
