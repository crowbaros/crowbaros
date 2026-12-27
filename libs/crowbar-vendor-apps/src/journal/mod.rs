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

use crate::beneath;
use crate::launcher;
use crate::output::Output;
use crate::store::{BACKUP, DOWNLOAD, Home, Lock, Record, UNPACKED};
use crowbar_actions::vendor_apps::catalog::INSTALL_RECORD;
use crowbar_actions::vendor_apps::recipe::check_name;

#[cfg(test)]
pub(crate) mod tests;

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
    /// A launcher's entry or icon, or the recipe of a website the person adds:
    /// a file, never a folder.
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
        return crowbar_actions::vendor_apps::recipe::check_creates(path)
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
        [".config", "crowbaros", "recipes", file] if file.ends_with(".toml") || file.ends_with(".png") => {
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
    step: Option<crate::step::Group>,
}

pub(crate) struct JournalState<'a> {
    home: &'a Home,
    app: String,
    id: String,
    entries: Vec<Entry>,
    step: Option<crate::step::Group>,
    done: bool,
    #[cfg(test)]
    pub(crate) stop_wait: std::time::Duration,
    /// For a test: what removing what was set aside reports.
    #[cfg(test)]
    pub(crate) clean_up_fails: bool,
    /// For a test: `take` stops once the journal names the path, as a kill
    /// there would.
    #[cfg(test)]
    pub(crate) stop_after_naming: bool,
}

impl<'a> JournalState<'a> {
    fn stop_wait(&self) -> std::time::Duration {
        #[cfg(test)]
        {
            self.stop_wait
        }
        #[cfg(not(test))]
        {
            crate::step::STOP_WAIT
        }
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

    pub(crate) fn step_started(&mut self, group: crate::step::Group) -> Result<(), String> {
        self.step = Some(group);
        self.save()
    }

    fn clean_up(&self, out: &Output<'_>) -> Vec<String> {
        #[cfg(test)]
        if self.clean_up_fails {
            return vec!["what was set aside could not be removed".into()];
        }
        clean_up(self.home, &self.app, &self.entries, out)
    }
}

/// An install under way, until `commit`. Dropped before that, it is undone.
pub(crate) struct Journal<'a, 'o> {
    pub(crate) state: JournalState<'a>,
    pub(crate) output: &'a Output<'o>,
}

/// Stops the process here, as a kill would, when a test asks: no
/// destructor runs, so the next run's lock has to put things right.
#[cfg(feature = "test-support")]
fn stop_point(point: &str) {
    if std::env::var_os("CROWBAR_INSTALL_TEST_STOP_AT").is_some_and(|at| at == point) {
        crate::sys::exit_at_once(137);
    }
}

impl<'a, 'o> Journal<'a, 'o> {
    /// Begins an install of `app`, writing its journal before anything else.
    pub(crate) fn begin(
        home: &'a Home,
        app: &str,
        _lock: &Lock,
        output: &'a Output<'o>,
    ) -> Result<Journal<'a, 'o>, String> {
        check_name(app)?;
        refuse_while_kept(home, app, "installed")?;
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let state = JournalState {
            home,
            app: app.to_string(),
            id: format!("{}-{nanos}", std::process::id()),
            entries: Vec::new(),
            step: None,
            done: false,
            #[cfg(test)]
            stop_wait: crate::step::STOP_WAIT,
            #[cfg(test)]
            clean_up_fails: false,
            #[cfg(test)]
            stop_after_naming: false,
        };
        state.save()?;
        Ok(Journal { state, output })
    }

    /// Takes over `path`, from the home, for this install: it is written in
    /// the journal, and what is there is set aside, before the install puts
    /// anything there. Undone, what the install put there goes and what was
    /// set aside comes back. A folder on the way that is a link is refused.
    pub(crate) fn take(&mut self, path: &str) -> Result<(), String> {
        self.take_as(path, false)
    }

    /// Takes over a path a vendor's install step makes, as `take` does.
    pub(crate) fn take_for_step(&mut self, path: &str) -> Result<(), String> {
        self.take_as(path, true)
    }

    fn take_as(&mut self, path: &str, by_step: bool) -> Result<(), String> {
        if self.state.entries.iter().any(|entry| entry.path == path) {
            return Ok(());
        }
        let Some(kind) = taken(path, by_step) else {
            return Err(format!("~/{path} is not a path an install may take over"));
        };
        let (folder, name) = split(path);
        let dir = beneath::dir(self.state.home.root(), folder, false)?;
        let there = dir.as_ref().and_then(|dir| dir.kind(name));
        // Only take over matching kinds (links for Link, files for Launcher); leave user files intact.
        let fits = match (kind, there) {
            (_, None) | (Taken::Made, _) => true,
            (Taken::Link, Some(found)) => found == beneath::Kind::Link,
            (Taken::Launcher, Some(found)) => found == beneath::Kind::File,
        };
        if !fits {
            self.output.err_line(&format!(
                "crowbar vendor-apps: ~/{path} is not the {} the app put there, so it is left as it is",
                if kind == Taken::Link { "link" } else { "file" }
            ));
            return Ok(());
        }
        let had = there.is_some();
        let backup = backup_name(name);
        if let Some(dir) = dir.as_ref().filter(|_| had) {
            // Remove any stale backup before saving the journal so rollback never restores another run's backup.
            remove(kind, dir, &backup)?;
        }
        self.state.entries.push(Entry {
            path: path.to_string(),
            had,
            by_step,
        });
        self.state.save()?;
        #[cfg(test)]
        if self.state.stop_after_naming {
            return Err("stopped once the journal named the path".into());
        }
        if let Some(dir) = dir.filter(|_| had) {
            dir.rename(name, &backup)?;
        }
        Ok(())
    }

    /// This install's id, which its vendor's install step carries.
    pub(crate) fn id(&self) -> &str {
        &self.state.id
    }

    /// Puts the staged folder where the app lives; the folder that was there
    /// is set aside until the install is committed.
    pub(crate) fn swap(&mut self, staged: &Path) -> Result<(), String> {
        self.state.home.swap_in(&self.state.app, staged)
    }

    /// Writes the record, with this install's id: from here, the install
    /// is whole. What was set aside then goes; if any of it cannot, that is
    /// said, and the next run's lock tries again.
    pub(crate) fn commit(mut self, record: &mut Record) -> Result<(), String> {
        record.install_id.clone_from(&self.state.id);
        #[cfg(feature = "test-support")]
        stop_point("before-record");
        self.state.home.write_record(&self.state.app, record)?;
        self.state.done = true;
        for problem in self.state.clean_up(self.output) {
            self.output.err_line(&format!(
                "crowbar vendor-apps: {} is installed, but {problem}; the next run tries again",
                self.state.app
            ));
        }
        Ok(())
    }
}

impl Drop for Journal<'_, '_> {
    fn drop(&mut self) {
        if !self.state.done {
            self.state.done = true;
            // Stop any processes left by the install step before rolling back files.
            if let Err(e) = stop_step(
                &self.state.app,
                self.state.step,
                &self.state.id,
                &self.state.entries,
                self.state.stop_wait(),
                self.output,
            ) {
                report_kept(&self.state.app, &e, self.output);
                return;
            }
            let problems = undo(self.state.home, &self.state.app, &self.state.entries, self.output);
            if problems.is_empty() && self.state.entries.iter().any(|entry| entry.by_step) {
                self.output.out_line(&format!(
                    "What was there before this install of {} began is put back.",
                    self.state.app
                ));
            }
            report_undone(&self.state.app, problems, false, self.output);
        }
    }
}

/// Whether a journal of `app`'s is still in the apps' folder.
pub(crate) fn kept(home: &Home, app: &str) -> bool {
    home.apps_dir()
        .is_ok_and(|apps| apps.kind(file_name(app).as_ref()).is_some())
}

/// Refuses to change `app`, saying why, while a journal of its is kept: it
/// is the only record of what its last install changed, until the next run
/// can finish with it. Called with the lock held.
pub(crate) fn refuse_while_kept(home: &Home, app: &str, what: &str) -> Result<(), String> {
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

pub(crate) fn refuse_while_any_kept(home: &Home) -> Result<(), String> {
    let mut kept = journals(&names_in(home)?, &Output::Discard).into_iter();
    let Some(app) = kept.find(|app| !is_in_place(home, app)) else {
        return Ok(());
    };
    Err(format!(
        "{app}: what its last install changed could not all be put right yet, and its journal, {}, is kept until \
         it can be",
        home.show(&home.apps().join(file_name(&app)))
    ))
}

fn is_in_place(home: &Home, app: &str) -> bool {
    let text = std::fs::read_to_string(home.apps().join(file_name(app))).unwrap_or_default();
    serde_json::from_str(&text).is_ok_and(|written: Written| is_committed(home, app, &written.id))
}

fn is_committed(home: &Home, app: &str, id: &str) -> bool {
    let record = home.record(app).ok().flatten();
    !id.is_empty() && record.is_some_and(|record| record.install_id == id)
}

/// Stops what is left of the install's step, if it had one, before it is
/// undone.
fn stop_step(
    app: &str,
    step: Option<crate::step::Group>,
    id: &str,
    entries: &[Entry],
    wait: std::time::Duration,
    out: &Output<'_>,
) -> Result<(), String> {
    if step.is_none() && !entries.iter().any(|entry| entry.by_step) {
        return Ok(());
    }
    if crate::step::stop_left(step, id, wait)? {
        out.err_line(&format!(
            "crowbar vendor-apps: {app}'s install step had left processes running, and they are stopped"
        ));
    }
    Ok(())
}

/// Says that an install is not put back yet, and why: its journal is kept
/// for the next run.
fn report_kept(app: &str, why: &str, out: &Output<'_>) {
    out.err_line(&format!(
        "crowbar vendor-apps: {app}'s last install is not put back yet: {why}. Its journal is kept, and the next \
         run tries again"
    ));
}

/// Says whether an install was put back whole, or what could not be.
fn report_undone(app: &str, problems: Vec<String>, stopped: bool, out: &Output<'_>) {
    if problems.is_empty() {
        if stopped {
            out.out_line(&format!(
                "{app}'s last install was stopped partway, so what was there before is back in place."
            ));
        }
        return;
    }
    out.err_line(&format!(
        "crowbar vendor-apps: {app}'s last install could not all be put back, and its journal is kept, so the \
         next run tries again:"
    ));
    for problem in problems {
        out.err_line(&format!("  {problem}"));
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
fn clean_up(home: &Home, app: &str, entries: &[Entry], out: &Output<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut links = launcher::Links::default();
    for entry in entries
        .iter()
        .filter(|e| e.had || launcher::is_entry(Path::new(&e.path)))
    {
        let Some(kind) = entry.taken() else {
            continue;
        };
        let (folder, name) = split(&entry.path);
        if let Err(e) = beneath::dir(home.root(), folder, false).and_then(|dir| match dir {
            Some(dir) => {
                if entry.had {
                    remove(kind, &dir, &backup_name(name))?;
                }
                if matches!(dir.kind(name), None | Some(beneath::Kind::File)) {
                    links.changed(Path::new(&entry.path), dir);
                }
                Ok(())
            }
            None => Ok(()),
        }) {
            problems.push(e);
        }
    }
    links.refresh(out);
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
fn undo(home: &Home, app: &str, entries: &[Entry], out: &Output<'_>) -> Vec<String> {
    let mut problems = Vec::new();
    let mut links = launcher::Links::default();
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
            Ok(())
        } else {
            remove(kind, &dir, name).map(|_| ())
        };
        if let Err(e) = result {
            problems.push(e);
        } else {
            links.changed(Path::new(&entry.path), dir);
        }
    }
    links.refresh(out);
    // Keep the backup and journal until every taken path has been restored cleanly.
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
pub(crate) fn recover(home: &Home, app: &str, out: &Output<'_>) -> Result<(), String> {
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
    // Stop any leftover install-step processes before rolling back or cleaning up.
    if let Err(e) = stop_step(
        app,
        written.step,
        &written.id,
        &written.entries,
        crate::step::STOP_WAIT,
        out,
    ) {
        report_kept(app, &e, out);
        return Ok(());
    }
    if is_committed(home, app, &written.id) {
        for problem in clean_up(home, app, &written.entries, out) {
            out.err_line(&format!(
                "crowbar vendor-apps: {app} is installed, but {problem}; the next run tries again"
            ));
        }
    } else {
        report_undone(app, undo(home, app, &written.entries, out), true, out);
    }
    Ok(())
}

/// Holds the apps' folder for this process alone until the lock is dropped,
/// and puts right what an install that was stopped partway left: its
/// staging folder goes, with what its vendor's install step had made;
/// an app whose new folder was not finished gets back the folder it
/// had; and a folder with no record and no earlier one to go back to
/// goes.
pub(crate) fn lock(home: &Home, out: &Output<'_>) -> Result<Lock, String> {
    let lock = home.hold()?;
    put_right(home, out)?;
    Ok(lock)
}

pub(crate) fn lock_if_free(home: &Home, out: &Output<'_>) -> Result<Option<Lock>, String> {
    let lock = home.hold_if_free()?;
    if lock.is_some() {
        put_right(home, out)?;
    }
    Ok(lock)
}

fn names_in(home: &Home) -> Result<Vec<String>, String> {
    let entries = std::fs::read_dir(home.apps()).map_err(|e| e.to_string())?;
    Ok(entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect())
}

fn put_right(home: &Home, out: &Output<'_>) -> Result<(), String> {
    let apps = home.apps();
    let names = names_in(home)?;
    for name in &names {
        if name.starts_with(".staging-") {
            let _ = std::fs::remove_dir_all(apps.join(name));
        }
        if name.starts_with(DOWNLOAD) && !is_being_downloaded(name) {
            let _ = std::fs::remove_file(apps.join(name));
        }
        if name.starts_with(UNPACKED) && !is_being_downloaded(name) {
            let _ = std::fs::remove_dir_all(apps.join(name));
        }
    }
    for app in journals(&names, out) {
        recover(home, &app, out)?;
    }
    for name in &names {
        let Some(app) = name.strip_prefix(BACKUP) else {
            continue;
        };
        if check_name(app).is_err() {
            out.err_line(&format!(
                "crowbar vendor-apps: {name} is not an app's set-aside folder, so it is left as it is"
            ));
        } else if kept(home, app) {
            // The journal kept is what decides for this app, next time.
        } else if home.backup(app).exists() {
            home.recover(app, out)?;
        }
    }
    for name in &names {
        if name.starts_with('.') || !apps.join(name).is_dir() || apps.join(name).join(INSTALL_RECORD).exists() {
            continue;
        }
        if check_name(name).is_err() {
            out.err_line(&format!(
                "crowbar vendor-apps: {name} is not an app's folder, so it is left as it is"
            ));
        } else if kept(home, name) {
            // The journal kept is what decides for this app, next time.
        } else if let Err(e) = home.remove_app(name) {
            out.err_line(&format!("crowbar vendor-apps: {e}"));
        }
    }
    Ok(())
}

fn is_being_downloaded(file: &str) -> bool {
    file.rsplit_once('-')
        .is_some_and(|(_, pid)| pid.parse::<u32>().is_ok() && Path::new("/proc").join(pid).exists())
}

/// The names of the apps with a journal in the apps' folder. A name that is
/// not an app's is said, and its file left for the person to look at.
pub(crate) fn journals(names: &[String], out: &Output<'_>) -> Vec<String> {
    names
        .iter()
        .filter_map(|n| Some((n, n.strip_prefix(".journal-")?.strip_suffix(".json")?)))
        .filter_map(|(file, app)| match check_name(app) {
            Ok(()) => Some(app.to_string()),
            Err(_) => {
                out.err_line(&format!(
                    "crowbar vendor-apps: {file} is not an app's journal, so it is left as it is"
                ));
                None
            }
        })
        .collect()
}
