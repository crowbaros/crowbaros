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
//! aside. After it, what was set aside is deleted. A part that cannot be
//! put back, or deleted, is said, and the journal is kept, so the next run
//! that takes the lock tries again.

use std::ffi::OsStr;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::vendor_apps::beneath;
use crate::vendor_apps::recipe::check_name;
#[cfg(test)]
use crate::vendor_apps::store::RECORD;
use crate::vendor_apps::store::{Home, Lock, Record};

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

/// What a path an install takes over is.
#[derive(Debug, PartialEq, Eq, Clone, Copy)]
enum Taken {
    /// A link in `~/.local/bin`: a file, never a folder.
    Link,
    /// A path an install step makes, under `check_creates`: a file or a
    /// folder.
    Made,
    /// A launcher's entry or icon: a file, never a folder.
    Launcher,
}

/// The parts of a path from the home, if it is written plainly: joined by
/// single `/`, none empty, `.`, or `..`, and no control character.
fn plain_parts(path: &str) -> Option<Vec<&str>> {
    let parts: Vec<&str> = path.split('/').collect();
    let plain = !path.chars().any(char::is_control)
        && parts
            .iter()
            .all(|part| !part.is_empty() && *part != "." && *part != "..");
    plain.then_some(parts)
}

/// What an install may take over at this path from the home: one of the
/// places an install writes, at its exact depth. A journal that names any
/// other path is not followed.
fn taken(path: &str, by_step: bool) -> Option<Taken> {
    if by_step {
        return crate::vendor_apps::recipe::check_creates(path)
            .is_ok()
            .then_some(Taken::Made);
    }
    match plain_parts(path)?.as_slice() {
        [".local", "bin", _] => Some(Taken::Link),
        [".local", "share", "applications", entry] if entry.ends_with(".desktop") => Some(Taken::Launcher),
        [".local", "share", "icons", icon] | [".local", "share", "icons", "hicolor", _, "apps", icon]
            if icon.ends_with(".png") || icon.ends_with(".svg") =>
        {
            Some(Taken::Launcher)
        }
        _ => None,
    }
}

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
struct Entry {
    path: String,
    /// Whether anything was there, and is set aside.
    had: bool,
    /// Whether a vendor's install step makes it, as `install.creates` lists.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    by_step: bool,
}

impl Entry {
    fn taken(&self) -> Option<Taken> {
        taken(&self.path, self.by_step)
    }
}

#[derive(Serialize, Deserialize)]
struct Written {
    id: String,
    entries: Vec<Entry>,
    /// The process group of a vendor's install step while it runs.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    step: Option<crate::vendor_apps::step::Group>,
}

/// An install under way, until `commit`. Dropped before that, it is undone.
pub struct Journal<'a> {
    home: &'a Home,
    app: String,
    id: String,
    entries: Vec<Entry>,
    step: Option<crate::vendor_apps::step::Group>,
    done: bool,
    /// How long stopping what its step left may take.
    stop_wait: std::time::Duration,
    /// For a test: what removing what was set aside reports.
    #[cfg(test)]
    pub clean_up_fails: bool,
    /// For a test: `take` stops once the journal names the path, as a kill
    /// there would.
    #[cfg(test)]
    pub stop_after_naming: bool,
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
        check_name(app)?;
        // A journal kept because what it names could not all be put back is
        // the only record of that: no install writes over it. The lock is
        // held, so none can be made between this look and the write.
        refuse_while_kept(home, app, "installed")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let journal = Journal {
            home,
            app: app.to_string(),
            id: format!("{}-{nanos}", std::process::id()),
            entries: Vec::new(),
            step: None,
            done: false,
            stop_wait: crate::vendor_apps::step::STOP_WAIT,
            #[cfg(test)]
            clean_up_fails: false,
            #[cfg(test)]
            stop_after_naming: false,
        };
        journal.save()?;
        Ok(journal)
    }

    fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string(&Written {
            id: self.id.clone(),
            entries: self.entries.clone(),
            step: self.step,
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
        self.take_as(path, false)
    }

    /// Takes over a path a vendor's install step makes, as `take` does.
    pub fn take_for_step(&mut self, path: &str) -> Result<(), String> {
        self.take_as(path, true)
    }

    fn take_as(&mut self, path: &str, by_step: bool) -> Result<(), String> {
        if self.entries.iter().any(|entry| entry.path == path) {
            return Ok(());
        }
        let Some(kind) = taken(path, by_step) else {
            return Err(format!("~/{path} is not a path an install may take over"));
        };
        let (folder, name) = split(path);
        let dir = beneath::dir(self.home.root(), folder, false)?;
        let there = dir.as_ref().and_then(|dir| dir.kind(name));
        // A link's place holds a link, and a launcher's a file; anything else
        // there is not the app's, and is left as it is.
        let fits = match (kind, there) {
            (_, None) | (Taken::Made, _) => true,
            (Taken::Link, Some(found)) => found == beneath::Kind::Link,
            (Taken::Launcher, Some(found)) => found == beneath::Kind::File,
        };
        if !fits {
            crate::vendor_apps::emit_err_line(&format!(
                "crowbar-install: ~/{path} is not the {} the app put there, so it is left as it is",
                if kind == Taken::Link { "link" } else { "file" }
            ));
            return Ok(());
        }
        let had = there.is_some();
        let backup = backup_name(name);
        if let Some(dir) = dir.as_ref().filter(|_| had) {
            // What an earlier run left set aside goes first, so the journal
            // never names a path whose set-aside copy is not this run's.
            remove(kind, dir, &backup)?;
        }
        self.entries.push(Entry {
            path: path.to_string(),
            had,
            by_step,
        });
        self.save()?;
        #[cfg(test)]
        if self.stop_after_naming {
            return Err("stopped once the journal named the path".into());
        }
        if let Some(dir) = dir.filter(|_| had) {
            dir.rename(name, &backup)?;
        }
        Ok(())
    }

    /// This install's id, which its vendor's install step carries.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Writes down the process group of the vendor's install step, as soon
    /// as it runs, so that a run stopped meanwhile has it stopped by the
    /// next, before what it made is undone.
    pub fn step_started(&mut self, group: crate::vendor_apps::step::Group) -> Result<(), String> {
        self.step = Some(group);
        self.save()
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
            crate::vendor_apps::emit_err_line(&format!(
                "crowbar-install: {} is installed, but {problem}; the next run tries again",
                self.app
            ));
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
}

impl Drop for Journal<'_> {
    fn drop(&mut self) {
        if !self.done {
            self.done = true;
            // A step that failed, or ran out of time, or ended well before a
            // check after it failed, may have left processes that still
            // write; they are stopped before anything is put back.
            if let Err(e) = stop_step(&self.app, self.step, &self.id, &self.entries, self.stop_wait) {
                report_kept(&self.app, &e);
                return;
            }
            let problems = undo(self.home, &self.app, &self.entries);
            if problems.is_empty() && self.entries.iter().any(|entry| entry.by_step) {
                crate::vendor_apps::emit_out_line(&format!(
                    "What was there before this install of {} began is put back.",
                    self.app
                ));
            }
            report_undone(&self.app, problems, false);
        }
    }
}

/// Whether a journal of `app`'s is still in the apps' folder.
pub fn kept(home: &Home, app: &str) -> bool {
    home.apps_dir()
        .is_ok_and(|apps| apps.kind(file_name(app).as_ref()).is_some())
}

/// Refuses to change `app`, saying why, while a journal of its is kept: it
/// is the only record of what its last install changed, until the next run
/// can finish with it. Called with the lock held.
pub fn refuse_while_kept(home: &Home, app: &str, what: &str) -> Result<(), String> {
    if !kept(home, app) {
        return Ok(());
    }
    Err(format!(
        "{app} is not {what} now: what its last install changed could not all be put right yet, and its \
         journal, {}, is kept until it can be. Once what was in the way is put right, the next run finishes \
         with it, and {app} can be {what} again",
        home.show(&home.apps().join(file_name(app)))
    ))
}

/// Stops what is left of the install's step, if it had one, before it is
/// undone.
fn stop_step(
    app: &str,
    step: Option<crate::vendor_apps::step::Group>,
    id: &str,
    entries: &[Entry],
    wait: std::time::Duration,
) -> Result<(), String> {
    if step.is_none() && !entries.iter().any(|entry| entry.by_step) {
        return Ok(());
    }
    if crate::vendor_apps::step::stop_left(step, id, wait)? {
        crate::vendor_apps::emit_err_line(&format!(
            "crowbar-install: {app}'s install step had left processes running, and they are stopped"
        ));
    }
    Ok(())
}

/// Says that an install is not put back yet, and why: its journal is kept
/// for the next run.
fn report_kept(app: &str, why: &str) {
    crate::vendor_apps::emit_err_line(&format!(
        "crowbar-install: {app}'s last install is not put back yet: {why}. Its journal is kept, and the next \
         run tries again"
    ));
}

/// Says whether an install was put back whole, or what could not be.
fn report_undone(app: &str, problems: Vec<String>, stopped: bool) {
    if problems.is_empty() {
        if stopped {
            crate::vendor_apps::emit_out_line(&format!(
                "{app}'s last install was stopped partway, so what was there before is back in place."
            ));
        }
        return;
    }
    crate::vendor_apps::emit_err_line(&format!(
        "crowbar-install: {app}'s last install could not all be put back, and its journal is kept, so the \
         next run tries again:"
    ));
    for problem in problems {
        crate::vendor_apps::emit_err_line(&format!("  {problem}"));
    }
}

/// Removes `name` from `dir` as an install of this kind may: a folder with
/// all it holds only where an install step makes one; a link's or a
/// launcher's place, a file or a link alone, never a folder.
fn remove(kind: Taken, dir: &beneath::Dir, name: &OsStr) -> Result<bool, String> {
    match kind {
        Taken::Made => dir.remove_all(name),
        Taken::Link | Taken::Launcher => dir.remove_file(name),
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
/// What cannot be removed is said, and the journal kept.
fn clean_up(home: &Home, app: &str, entries: &[Entry]) -> Vec<String> {
    let mut problems = Vec::new();
    for entry in entries.iter().filter(|e| e.had) {
        let Some(kind) = entry.taken() else {
            continue;
        };
        let (folder, name) = split(&entry.path);
        if let Err(e) = beneath::dir(home.root(), folder, false).and_then(|dir| match dir {
            Some(dir) => remove(kind, &dir, &backup_name(name)).map(|_| ()),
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
/// app's folder too, then the journal. Each part that cannot be is
/// returned, and the journal is then kept for the next run.
fn undo(home: &Home, app: &str, entries: &[Entry]) -> Vec<String> {
    let mut problems = Vec::new();
    for entry in entries.iter().rev() {
        let shown = format!("~/{}", entry.path);
        let Some(kind) = entry.taken() else {
            problems.push(format!(
                "{shown} is not a path an install takes over, so it is left as it is"
            ));
            continue;
        };
        let (folder, name) = split(&entry.path);
        let dir = match beneath::dir(home.root(), folder, false) {
            Ok(Some(dir)) => dir,
            // Nothing was made there, and nothing set aside.
            Ok(None) => continue,
            Err(e) => {
                problems.push(e);
                continue;
            }
        };
        let backup = backup_name(name);
        if dir.kind(name) == Some(beneath::Kind::Dir) && kind != Taken::Made {
            problems.push(format!(
                "{shown} is a folder, which no install makes there, so it is left"
            ));
            continue;
        }
        let result = if entry.had {
            // Not set aside yet, it is still the one that was there.
            if dir.kind(&backup).is_some() {
                remove(kind, &dir, name).and_then(|_| dir.rename(&backup, name))
            } else {
                Ok(())
            }
        } else if kind == Taken::Link && !home.link_is_ours(&dir, name, app) {
            // Not this install's link: someone's own, put there since.
            Ok(())
        } else {
            remove(kind, &dir, name).map(|_| ())
        };
        if let Err(e) = result {
            problems.push(e);
        }
    }
    // The app's folder comes back once all else has; until then the journal
    // is kept, and with it the folder set aside.
    if problems.is_empty()
        && let Err(e) = home.put_back(app)
    {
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

/// Puts right an install of `app` that was stopped partway, from its
/// journal: undone if its record was not written with the journal's id,
/// else cleaned up. What cannot be put right is said, and the journal kept.
pub fn recover(home: &Home, app: &str) -> Result<(), String> {
    check_name(app)?;
    let apps = home.apps_dir()?;
    let path = home.apps().join(file_name(app));
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Ok(());
    };
    let Ok(written) = serde_json::from_str::<Written>(&text) else {
        // A journal cut short was written before anything it would name.
        home.put_back(app)?;
        return apps.remove_file(file_name(app).as_ref()).map(|_| ());
    };
    // A step the stopped run started is stopped first, so nothing it does
    // after this lands on what is put back.
    if let Err(e) = stop_step(
        app,
        written.step,
        &written.id,
        &written.entries,
        crate::vendor_apps::step::STOP_WAIT,
    ) {
        report_kept(app, &e);
        return Ok(());
    }
    let committed = !written.id.is_empty()
        && home
            .record(app)
            .ok()
            .flatten()
            .is_some_and(|r| r.install_id == written.id);
    if committed {
        for problem in clean_up(home, app, &written.entries) {
            crate::vendor_apps::emit_err_line(&format!(
                "crowbar-install: {app} is installed, but {problem}; the next run tries again"
            ));
        }
    } else {
        report_undone(app, undo(home, app, &written.entries), true);
    }
    Ok(())
}

/// The names of the apps with a journal in the apps' folder. A name that is
/// not an app's is said, and its file left for the person to look at.
pub fn journals(names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter_map(|n| Some((n, n.strip_prefix(".journal-")?.strip_suffix(".json")?)))
        .filter_map(|(file, app)| match check_name(app) {
            Ok(()) => Some(app.to_string()),
            Err(_) => {
                crate::vendor_apps::emit_err_line(&format!(
                    "crowbar-install: {file} is not an app's journal, so it is left as it is"
                ));
                None
            }
        })
        .collect()
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::vendor_apps::testdir::TestDir;
    use std::collections::BTreeMap;
    use std::fs;

    pub fn record(version: &str) -> Record {
        Record {
            recipe: "/r/codex.toml".into(),
            origin: "o".into(),
            asset: format!("codex-{version}"),
            sha256: "0".repeat(64),
            sha512: None,
            links: BTreeMap::from([("codex".to_string(), format!("codex-{version}"))]),
            version: vec!["codex".into()],
            creates: Vec::new(),
            install_id: String::new(),
            appimage: None,
            desktop: Vec::new(),
            deb_version: None,
            root_remove: Vec::new(),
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
            step: None,
            id: "x".into(),
            entries: vec![Entry {
                path: ".bashrc".into(),
                had: false,
                by_step: false,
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

    /// Writes a journal by hand, as a run stopped partway would leave it.
    fn left(home: &Home, id: &str, entries: &[(&str, bool)]) {
        let written = Written {
            step: None,
            id: id.into(),
            entries: entries
                .iter()
                .map(|(path, had)| Entry {
                    path: path.to_string(),
                    had: *had,
                    by_step: false,
                })
                .collect(),
        };
        fs::create_dir_all(home.apps()).unwrap();
        fs::write(
            home.apps().join(".journal-codex.json"),
            serde_json::to_string(&written).unwrap(),
        )
        .unwrap();
    }

    #[test]
    fn a_path_with_a_dot_part_or_at_another_depth_is_not_taken() {
        for path in [
            ".local/bin/.",
            ".local/bin/..",
            ".local/bin",
            ".local//bin/x",
            ".local/bin/x/y",
            ".local/./bin/x",
        ] {
            assert!(taken(path, false).is_none(), "{path}");
        }
        assert!(taken(".local/bin/codex", false).is_some());
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::create_dir_all(home.bin()).unwrap();
        fs::write(home.bin().join("other"), "someone's").unwrap();
        left(&home, "x", &[(".local/bin/.", false), (".local/bin/..", false)]);
        drop(home.lock().unwrap());
        assert_eq!(fs::read_to_string(home.bin().join("other")).unwrap(), "someone's");
    }

    #[test]
    fn a_stale_set_aside_copy_goes_before_the_journal_names_the_path() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::create_dir_all(home.bin()).unwrap();
        std::os::unix::fs::symlink("current", home.bin().join("codex")).unwrap();
        std::os::unix::fs::symlink("stale", home.bin().join(".codex.crowbar-install-backup")).unwrap();
        {
            let lock = home.lock().unwrap();
            let mut journal = Journal::begin(&home, "codex", &lock).unwrap();
            journal.stop_after_naming = true;
            assert!(journal.take(".local/bin/codex").is_err());
            // Stopped there.
            std::mem::forget(journal);
        }
        drop(home.lock().unwrap());
        assert_eq!(fs::read_link(home.bin().join("codex")).unwrap(), Path::new("current"));
        assert!(fs::symlink_metadata(home.bin().join(".codex.crowbar-install-backup")).is_err());
    }

    #[test]
    fn a_journal_with_no_id_is_undone_even_beside_a_record_with_none() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        {
            let lock = home.lock().unwrap();
            install(&home, &lock, "1").commit(&mut record("1")).unwrap();
        }
        // A record from before records had ids, and a journal with none.
        let mut old = record("1");
        old.install_id = String::new();
        home.write_record("codex", &old).unwrap();
        std::os::unix::fs::symlink(
            home.app("codex").join("codex-1"),
            home.bin().join(".codex.crowbar-install-backup"),
        )
        .unwrap();
        fs::remove_file(home.bin().join("codex")).unwrap();
        std::os::unix::fs::symlink(home.app("codex").join("codex-2"), home.bin().join("codex")).unwrap();
        left(&home, "", &[(".local/bin/codex", true)]);
        drop(home.lock().unwrap());
        assert_eq!(
            fs::read_link(home.bin().join("codex")).unwrap(),
            home.app("codex").join("codex-1")
        );
    }

    #[test]
    fn a_command_of_the_person_s_own_put_where_a_stopped_install_linked_stays() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::create_dir_all(home.bin()).unwrap();
        fs::write(home.bin().join("codex"), "the person's own").unwrap();
        left(&home, "x", &[(".local/bin/codex", false)]);
        drop(home.lock().unwrap());
        assert_eq!(
            fs::read_to_string(home.bin().join("codex")).unwrap(),
            "the person's own"
        );
    }

    #[test]
    fn what_cannot_be_put_back_keeps_the_journal_and_the_next_lock_finishes() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        {
            let lock = home.lock().unwrap();
            install(&home, &lock, "1").commit(&mut record("1")).unwrap();
            std::mem::forget(install(&home, &lock, "2"));
        }
        // ~/.local/bin is out of reach for now: a link in its place.
        let away = dir.path().join("bin-away");
        fs::rename(home.bin(), &away).unwrap();
        std::os::unix::fs::symlink(&away, home.bin()).unwrap();
        {
            let lock = home.lock().unwrap();
            assert!(home.apps().join(".journal-codex.json").exists());
            // No install writes over the journal kept.
            let error = Journal::begin(&home, "codex", &lock).err().unwrap();
            assert!(error.contains("is kept until it can be"), "{error}");
        }
        // Nothing of the app's folder is put back until the rest is: the old
        // folder waits, set aside, and the new one, with no record, stays.
        assert!(home.record("codex").unwrap().is_none());
        assert!(home.backup("codex").join(RECORD).exists());
        // A lock meanwhile leaves both to the journal, and serves other apps.
        fs::create_dir_all(home.app("tool")).unwrap();
        home.write_record("tool", &record("t")).unwrap();
        drop(home.lock().unwrap());
        assert!(home.backup("codex").join(RECORD).exists());
        assert!(home.app("codex").is_dir());
        assert!(home.installed().unwrap().contains_key("tool"));
        // Back within reach, the next lock finishes.
        fs::remove_file(home.bin()).unwrap();
        fs::rename(&away, home.bin()).unwrap();
        drop(home.lock().unwrap());
        assert!(!home.apps().join(".journal-codex.json").exists());
        assert_eq!(installed(&home), ("codex-1".into(), home.app("codex").join("codex-1")));
        assert!(!home.bin().join(".codex.crowbar-install-backup").exists());
    }

    #[test]
    fn what_a_step_left_running_past_the_wait_keeps_the_journal_and_nothing_is_put_back() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let mut sleeper;
        {
            let lock = home.lock().unwrap();
            let mut journal = Journal::begin(&home, "codex", &lock).unwrap();
            journal.take_for_step(".local/share/codex").unwrap();
            fs::create_dir_all(home.root().join(".local/share/codex")).unwrap();
            sleeper = std::process::Command::new("sleep")
                .arg("30")
                .env(crate::vendor_apps::step::MARKER, journal.id())
                .spawn()
                .unwrap();
            crate::vendor_apps::step::wait_until_marked(sleeper.id(), journal.id());
            journal.stop_wait = std::time::Duration::ZERO;
            drop(journal);
            assert!(home.apps().join(".journal-codex.json").exists());
            assert!(
                home.root().join(".local/share/codex").is_dir(),
                "nothing is put back yet"
            );
        }
        // The next run stops it, then puts things back.
        drop(home.lock().unwrap());
        assert!(sleeper.wait().unwrap().code().is_none());
        assert!(!home.root().join(".local/share/codex").exists());
        assert!(!home.apps().join(".journal-codex.json").exists());
    }

    #[test]
    fn a_launcher_path_is_taken_only_as_a_file_at_its_own_depth() {
        for path in [
            ".local/share/applications/t3-code.desktop",
            ".local/share/icons/t3-code.png",
            ".local/share/icons/hicolor/64x64/apps/t3-code.png",
        ] {
            assert_eq!(taken(path, false), Some(Taken::Launcher), "{path}");
        }
        for path in [
            ".local/share/applications/.",
            ".local/share/icons/.",
            ".local/share/icons/hicolor",
            ".local/share/icons/hicolor/64x64",
            ".local/share/icons/hicolor/64x64/apps",
            ".local/share/applications",
        ] {
            assert_eq!(taken(path, false), None, "{path}");
        }
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let apps = home.icons().join("hicolor/64x64/apps");
        fs::create_dir_all(&apps).unwrap();
        fs::write(apps.join("other.png"), "another app's").unwrap();
        fs::create_dir_all(home.applications()).unwrap();
        fs::write(home.applications().join("other.desktop"), "another app's").unwrap();
        left(
            &home,
            "x",
            &[
                (".local/share/icons/hicolor", false),
                (".local/share/icons/.", false),
                (".local/share/applications/.", false),
            ],
        );
        drop(home.lock().unwrap());
        assert_eq!(fs::read_to_string(apps.join("other.png")).unwrap(), "another app's");
        assert!(home.applications().join("other.desktop").exists());
    }
}
