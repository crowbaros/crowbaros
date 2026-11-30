//! What an install changes, written down before it changes it, so that a
//! failure, or a run that is stopped, can put back everything as it was.
//!
//! The journal, `apps/.journal-<name>.json`, is written before anything
//! outside the apps' folder changes. It names each path from the home that
//! the install takes over, such as a link in `~/.local/bin`, and whether
//! anything was there. Whatever was there is set aside beside it, in the
//! same folder, as `.<name>.crowbar-install-backup`, never deleted until the
//! install is whole. The app's folder is set aside as `apps/.backup-<name>`.
//!
//! The record, written last with the journal's id in it, is the point of
//! no return. Before it, a failure in this run, or the next run's lock
//! after a stop, removes what the install added and puts back what it set
//! aside. After it, what was set aside is deleted.

use std::ffi::OsStr;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::beneath;
use crate::store::{Home, Lock, Record};

/// Where in the apps' folder an app's journal is.
fn file_name(app: &str) -> String {
    format!(".journal-{app}.json")
}

/// What is set aside beside a path while an install holds it.
fn backup_name(name: &OsStr) -> std::ffi::OsString {
    let mut backup = std::ffi::OsString::from(".");
    backup.push(name);
    backup.push(".crowbar-install-backup");
    backup
}

/// Whether an install may take over this path from the home: one of the
/// places an install writes, reached plainly. A journal that names any
/// other is not followed.
fn allowed(path: &str) -> bool {
    let plain = Path::new(path)
        .components()
        .all(|c| matches!(c, std::path::Component::Normal(_)));
    let link = path
        .strip_prefix(".local/bin/")
        .is_some_and(|name| !name.is_empty() && !name.contains('/'));
    plain && link
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Entry {
    path: String,
    /// Whether anything was there, and is set aside.
    had: bool,
}

#[derive(Serialize, Deserialize)]
struct Written {
    id: String,
    entries: Vec<Entry>,
}

/// An install under way, until `commit`. Dropped before that, it is undone.
pub struct Journal<'a> {
    home: &'a Home,
    app: String,
    id: String,
    entries: Vec<Entry>,
    done: bool,
    /// For a test: what removing what was set aside reports.
    #[cfg(test)]
    pub clean_up_fails: bool,
}

/// Stops the process here, as a kill would, when a test asks: no
/// destructor runs, so the next run's lock has to put things right.
fn stop_point(point: &str) {
    if std::env::var_os("CROWBAR_INSTALL_TEST_STOP_AT").is_some_and(|at| at == point) {
        // SAFETY: _exit(2) ends the process at once, as a kill does.
        unsafe { libc::_exit(137) }
    }
}

impl<'a> Journal<'a> {
    /// Begins an install of `app`, writing its journal before anything else.
    pub fn begin(home: &'a Home, app: &str, _lock: &Lock) -> Result<Journal<'a>, String> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let journal = Journal {
            home,
            app: app.to_string(),
            id: format!("{}-{nanos}", std::process::id()),
            entries: Vec::new(),
            done: false,
            #[cfg(test)]
            clean_up_fails: false,
        };
        journal.save()?;
        Ok(journal)
    }

    fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string(&Written {
            id: self.id.clone(),
            entries: self.entries.clone(),
        })
        .map_err(|e| e.to_string())?;
        let apps = self.home.apps_dir()?;
        apps.write(file_name(&self.app).as_ref(), text.as_bytes(), 0o644)
    }

    /// Takes over `path`, from the home, for this install: it is written in
    /// the journal, and what is there is set aside, before the install puts
    /// anything there. Undone, what the install put there goes and what was
    /// set aside comes back. A folder on the way that is a link is refused.
    pub fn take(&mut self, path: &str) -> Result<(), String> {
        if self.entries.iter().any(|entry| entry.path == path) {
            return Ok(());
        }
        if !allowed(path) {
            return Err(format!("~/{path} is not a path an install may take over"));
        }
        let (folder, name) = split(path);
        let dir = beneath::dir(self.home.root(), folder, false)?;
        let had = dir.as_ref().is_some_and(|dir| dir.kind(name).is_some());
        self.entries.push(Entry {
            path: path.to_string(),
            had,
        });
        self.save()?;
        if let Some(dir) = dir.filter(|_| had) {
            let backup = backup_name(name);
            dir.remove_all(&backup)?;
            dir.rename(name, &backup)?;
        }
        Ok(())
    }

    /// Puts the staged folder where the app lives; the folder that was there
    /// is set aside until the install is committed.
    pub fn swap(&mut self, staged: &Path) -> Result<(), String> {
        self.home.swap_in(&self.app, staged)
    }

    /// Writes the record, with this install's id: from here, the install
    /// is whole. What was set aside then goes; if any of it cannot, that is
    /// said, and the next run's lock tries again.
    pub fn commit(mut self, record: &mut Record) -> Result<(), String> {
        record.install_id = self.id.clone();
        stop_point("before-record");
        self.home.write_record(&self.app, record)?;
        self.done = true;
        for problem in self.clean_up() {
            eprintln!(
                "crowbar-install: {} is installed, but {problem}; the next run tries again",
                self.app
            );
        }
        Ok(())
    }

    /// After the record: what was set aside, and the journal, go.
    fn clean_up(&self) -> Vec<String> {
        #[cfg(test)]
        if self.clean_up_fails {
            return vec!["what was set aside could not be removed".into()];
        }
        clean_up(self.home, &self.app, &self.entries)
    }

    fn undo(&mut self) {
        undo(self.home, &self.app, &self.entries);
        self.done = true;
    }
}

impl Drop for Journal<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.undo();
        }
    }
}

fn split(path: &str) -> (&Path, &OsStr) {
    let path = Path::new(path);
    (
        path.parent().unwrap_or(Path::new("")),
        path.file_name().unwrap_or_default(),
    )
}

/// Removes what was set aside, the app's old folder, and the journal.
/// What cannot be removed is said.
fn clean_up(home: &Home, app: &str, entries: &[Entry]) -> Vec<String> {
    let mut problems = Vec::new();
    for entry in entries.iter().filter(|e| e.had && allowed(&e.path)) {
        let (folder, name) = split(&entry.path);
        if let Err(e) = beneath::dir(home.root(), folder, false).and_then(|dir| match dir {
            Some(dir) => dir.remove_all(&backup_name(name)).map(|_| ()),
            None => Ok(()),
        }) {
            problems.push(e);
        }
    }
    if let Err(e) = home.drop_backup(app) {
        problems.push(e);
    }
    if problems.is_empty()
        && let Err(e) = home
            .apps_dir()
            .and_then(|apps| apps.remove_file(file_name(app).as_ref()))
    {
        problems.push(e);
    }
    problems
}

/// Removes what the install added and puts back what it set aside, the
/// app's folder too, then the journal.
fn undo(home: &Home, app: &str, entries: &[Entry]) {
    for entry in entries.iter().rev().filter(|e| allowed(&e.path)) {
        let (folder, name) = split(&entry.path);
        let Ok(Some(dir)) = beneath::dir(home.root(), folder, false) else {
            continue;
        };
        let backup = backup_name(name);
        if entry.had {
            // Not set aside yet, it is still the one that was there.
            if dir.kind(&backup).is_some() {
                let _ = dir.remove_all(name);
                let _ = dir.rename(&backup, name);
            }
        } else {
            let _ = dir.remove_all(name);
        }
    }
    home.put_back(app);
    if let Ok(apps) = home.apps_dir() {
        let _ = apps.remove_file(file_name(app).as_ref());
    }
}

/// Puts right an install of `app` that was stopped partway, from its
/// journal: undone if its record was not written, else cleaned up.
pub fn recover(home: &Home, app: &str) -> Result<(), String> {
    let apps = home.apps_dir()?;
    let path = home.apps().join(file_name(app));
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let Ok(written) = serde_json::from_str::<Written>(&text) else {
        // A journal cut short was written before anything it would name.
        home.put_back(app);
        return apps.remove_file(file_name(app).as_ref()).map(|_| ());
    };
    let committed = home
        .record(app)
        .ok()
        .flatten()
        .is_some_and(|r| r.install_id == written.id);
    if committed {
        for problem in clean_up(home, app, &written.entries) {
            eprintln!("crowbar-install: {problem}");
        }
    } else {
        undo(home, app, &written.entries);
        println!("{app}'s last install was stopped partway, so what was there before is back in place.");
    }
    Ok(())
}

/// The names of the apps with a journal in the apps' folder.
pub fn journals(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter_map(|n| n.strip_prefix(".journal-")?.strip_suffix(".json"))
        .map(String::from)
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::testdir::TestDir;
    use std::collections::BTreeMap;
    use std::fs;

    pub fn record(version: &str) -> Record {
        Record {
            recipe: "/r/codex.toml".into(),
            origin: "o".into(),
            asset: format!("codex-{version}"),
            sha256: "0".repeat(64),
            links: BTreeMap::from([("codex".to_string(), format!("codex-{version}"))]),
            version: vec!["codex".into()],
            install_id: String::new(),
        }
    }

    /// Installs codex of `version` as an install does, linking `codex` to
    /// `codex-<version>`, and returns the journal, not yet committed.
    fn install<'a>(home: &'a Home, lock: &Lock, version: &str) -> Journal<'a> {
        let mut journal = Journal::begin(home, "codex", lock).unwrap();
        let staging = home.staging("codex", lock).unwrap();
        let staged = staging.path.join("app");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join(format!("codex-{version}")), version).unwrap();
        journal.swap(&staged).unwrap();
        journal.take(".local/bin/codex").unwrap();
        home.link("codex", "codex", &format!("codex-{version}")).unwrap();
        std::mem::forget(staging);
        journal
    }

    fn installed(home: &Home) -> (String, std::path::PathBuf) {
        (
            home.record("codex").unwrap().unwrap().asset,
            fs::read_link(home.bin().join("codex")).unwrap(),
        )
    }

    #[test]
    fn a_committed_install_keeps_no_journal_nor_anything_set_aside() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        install(&home, &lock, "1").commit(&mut record("1")).unwrap();
        install(&home, &lock, "2").commit(&mut record("2")).unwrap();
        assert_eq!(installed(&home), ("codex-2".into(), home.app("codex").join("codex-2")));
        let mut names: Vec<_> = fs::read_dir(home.apps())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        names.retain(|n| !n.to_string_lossy().starts_with(".staging-"));
        names.sort();
        assert_eq!(names, [".lock", "codex"]);
        let bin: Vec<_> = fs::read_dir(home.bin())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(bin, ["codex"]);
    }

    #[test]
    fn an_install_dropped_before_its_record_puts_back_the_folder_and_the_link() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        install(&home, &lock, "1").commit(&mut record("1")).unwrap();
        drop(install(&home, &lock, "2"));
        assert_eq!(installed(&home), ("codex-1".into(), home.app("codex").join("codex-1")));
        assert!(home.app("codex").join("codex-1").is_file());
    }

    #[test]
    fn an_install_stopped_after_its_link_changed_is_put_back_by_the_next_lock() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        {
            let lock = home.lock().unwrap();
            install(&home, &lock, "1").commit(&mut record("1")).unwrap();
            // Stopped after the link pointed at a file of the new release.
            std::mem::forget(install(&home, &lock, "2"));
        }
        drop(home.lock().unwrap());
        assert_eq!(installed(&home), ("codex-1".into(), home.app("codex").join("codex-1")));
        assert!(home.app("codex").join("codex-1").is_file());
        assert!(!home.bin().join(".codex.crowbar-install-backup").exists());
        // A first install stopped the same way leaves nothing.
        let other = dir.path().join("other");
        fs::create_dir_all(&other).unwrap();
        let home = Home::at(&other);
        {
            let lock = home.lock().unwrap();
            std::mem::forget(install(&home, &lock, "1"));
        }
        drop(home.lock().unwrap());
        assert!(!home.app("codex").exists());
        assert!(fs::symlink_metadata(home.bin().join("codex")).is_err());
    }

    #[test]
    fn an_install_stopped_after_its_record_keeps_it_and_clears_what_was_set_aside() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        {
            let lock = home.lock().unwrap();
            install(&home, &lock, "1").commit(&mut record("1")).unwrap();
            let mut journal = install(&home, &lock, "2");
            journal.clean_up_fails = true;
            // The record is the point of no return: a backup left is said, not an error.
            journal.commit(&mut record("2")).unwrap();
            assert!(home.apps().join(".backup-codex").exists());
        }
        drop(home.lock().unwrap());
        assert_eq!(installed(&home), ("codex-2".into(), home.app("codex").join("codex-2")));
        assert!(!home.apps().join(".backup-codex").exists());
        assert!(!home.bin().join(".codex.crowbar-install-backup").exists());
        assert!(!home.apps().join(".journal-codex.json").exists());
    }

    #[test]
    fn a_journal_that_names_a_path_no_install_takes_is_not_followed() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::write(dir.path().join(".bashrc"), "mine").unwrap();
        let lock = home.lock().unwrap();
        let mut journal = Journal::begin(&home, "codex", &lock).unwrap();
        assert!(journal.take(".bashrc").is_err());
        assert!(journal.take(".local/bin/../../.bashrc").is_err());
        drop(journal);
        let written = Written {
            id: "x".into(),
            entries: vec![Entry {
                path: ".bashrc".into(),
                had: false,
            }],
        };
        fs::write(
            home.apps().join(".journal-codex.json"),
            serde_json::to_string(&written).unwrap(),
        )
        .unwrap();
        drop(lock);
        drop(home.lock().unwrap());
        assert_eq!(fs::read_to_string(dir.path().join(".bashrc")).unwrap(), "mine");
    }
}
