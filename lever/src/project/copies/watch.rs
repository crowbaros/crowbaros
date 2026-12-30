use super::super::entries::changed;
use super::{File, Path, ProjectError, Result, failure, open_folder, stage::pinned};
use crowbar_fs::inotify::Inotify;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::io::{self, ErrorKind};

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

pub(super) struct RuleWatch {
    changes: Inotify,
    inputs: BTreeMap<i32, Inputs>,
}

fn failed(_: io::Error) -> ProjectError {
    failure("Lever couldn’t watch this folder for changes. Try again shortly.")
}

impl RuleWatch {
    pub(super) fn new(root: &File) -> Result<Self> {
        let mut watch = Self {
            changes: Inotify::new().map_err(failed)?,
            inputs: BTreeMap::new(),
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
        Ok(())
    }

    pub(super) fn all(&mut self, dir: &File) -> Result<()> {
        self.folder(dir)?.all = true;
        Ok(())
    }

    pub(super) fn ignores(&mut self, dir: &File) -> Result<()> {
        self.folder(dir)?.selection = true;
        Ok(())
    }

    pub(super) fn external(&mut self, path: &Path) -> Result<()> {
        let mut parent = Path::new("/").to_owned();
        for name in path.strip_prefix("/").map_err(|_| changed())? {
            let wd = match self.changes.add_watch(&parent, MASK | libc::IN_ONLYDIR) {
                Ok(wd) => wd,
                Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => return Ok(()),
                Err(e) => return Err(failed(e)),
            };
            self.inputs.entry(wd).or_default().names.insert(name.to_owned());
            parent.push(name);
        }
        match self.changes.add_watch(path, MASK) {
            Ok(wd) => self.inputs.entry(wd).or_default().all = true,
            Err(e) if matches!(e.kind(), ErrorKind::NotFound | ErrorKind::NotADirectory) => {}
            Err(e) => return Err(failed(e)),
        }
        Ok(())
    }

    pub(super) fn repository(&mut self, admin: &Path, common: &Path) -> Result<()> {
        self.folder(&open_folder(admin)?)?
            .names
            .extend(["index", "index.lock", "commondir", "gitdir"].map(OsString::from));
        self.named(&open_folder(common)?, OsStr::new("info"))?;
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

    pub(super) fn confirm(&self) -> Result<()> {
        let batch = self.changes.read(64 * 1024);
        if batch.more
            || batch.overflowed
            || batch.events.iter().any(|event| {
                event.watch_lost()
                    || event.name.as_ref().is_none_or(|name| {
                        self.inputs
                            .get(&event.wd)
                            .is_none_or(|inputs| inputs.changed(name, event.mask))
                    })
            })
        {
            return Err(changed());
        }
        Ok(())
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
