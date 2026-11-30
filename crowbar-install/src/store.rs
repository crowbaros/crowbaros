//! Where an installed app lives in the person's home, and the record the
//! command keeps of it. Every path comes from HOME alone (ADR 0040), never
//! from the XDG variables, so it is the same for every login.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::beneath;

/// The record of an install, kept in the app's own folder, so the folder
/// and its record are put in place, and removed, as one. It is written
/// last, once all else is in place: a folder with no record is an install
/// that did not finish.
pub const RECORD: &str = ".crowbar-install.json";
/// Where an app's installed folder waits while a new one takes its place,
/// `apps/.backup-<name>`, until the new one's record is written.
const BACKUP: &str = ".backup-";
/// The apps' folder, from the home.
const APPS: &str = ".local/share/crowbaros/apps";
/// `~/.local/bin`, from the home.
const BIN: &str = ".local/bin";

pub struct Home {
    home: PathBuf,
}

impl Home {
    pub fn from_env() -> Result<Home, String> {
        match std::env::var_os("HOME").map(PathBuf::from) {
            Some(home) if home.is_absolute() => Ok(Home { home }),
            _ => Err("HOME is not set to a folder's full path".into()),
        }
    }

    #[cfg(test)]
    pub fn at(home: &Path) -> Home {
        Home { home: home.into() }
    }

    /// `~/.local/share/crowbaros/apps`, which holds a folder for each app.
    pub fn apps(&self) -> PathBuf {
        self.home.join(APPS)
    }

    pub fn app(&self, name: &str) -> PathBuf {
        self.apps().join(name)
    }

    /// `~/.local/bin`, where each program a recipe names is linked.
    pub fn bin(&self) -> PathBuf {
        self.home.join(BIN)
    }

    /// `~/.config/crowbaros/recipes`, where the person's own recipes are.
    pub fn recipes(&self) -> PathBuf {
        self.home.join(".config/crowbaros/recipes")
    }

    /// A path as the person reads it, with `~` for their home.
    pub fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// Holds the apps' folder for this process alone until it is dropped,
    /// and puts right what an install that was stopped partway left: its
    /// staging folder goes; an app whose new folder was not finished gets
    /// back the folder it had; and a folder with no record and no earlier
    /// one to go back to goes.
    pub fn lock(&self) -> Result<Lock, String> {
        // Made, and opened, with no link followed on the way.
        beneath::dir(&self.home, Path::new(APPS), true)?;
        let apps = self.apps();
        let file = File::create(apps.join(".lock")).map_err(|e| format!("cannot open the apps' lock: {e}"))?;
        file.lock().map_err(|e| format!("cannot take the apps' lock: {e}"))?;
        let names: Vec<String> = fs::read_dir(&apps)
            .map_err(|e| e.to_string())?
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        for name in &names {
            if name.starts_with(".staging-") {
                let _ = fs::remove_dir_all(apps.join(name));
            }
        }
        for name in &names {
            if let Some(app) = name.strip_prefix(BACKUP) {
                self.recover(app)?;
            }
        }
        for name in &names {
            if !name.starts_with('.') && apps.join(name).is_dir() && !apps.join(name).join(RECORD).exists() {
                let _ = fs::remove_dir_all(apps.join(name));
            }
        }
        Ok(Lock { _file: file })
    }

    /// After a swap that was stopped: the new folder, if it has its record,
    /// stays, and the old one goes; else the old one comes back.
    fn recover(&self, name: &str) -> Result<(), String> {
        let (app, backup) = (self.app(name), self.backup(name));
        if app.join(RECORD).exists() {
            return fs::remove_dir_all(&backup).map_err(|e| format!("cannot remove {}: {e}", backup.display()));
        }
        match fs::remove_dir_all(&app) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(format!("cannot remove {}: {e}", app.display())),
            _ => {}
        }
        fs::rename(&backup, &app).map_err(|e| format!("cannot put back {name}'s folder: {e}"))?;
        println!("{name}'s last install was stopped partway, so the one before it is back in place.");
        Ok(())
    }

    fn backup(&self, name: &str) -> PathBuf {
        self.apps().join(format!("{BACKUP}{name}"))
    }

    /// A folder to download and unpack into before anything is put in
    /// place. Dropped, it is removed with all it holds.
    pub fn staging(&self, name: &str, _lock: &Lock) -> Result<Staging, String> {
        let path = self.apps().join(format!(".staging-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).map_err(|e| format!("cannot make {}: {e}", path.display()))?;
        Ok(Staging { path })
    }

    /// Each installed app's record, by name.
    pub fn installed(&self) -> Result<BTreeMap<String, Record>, String> {
        let mut apps = BTreeMap::new();
        let entries = match fs::read_dir(self.apps()) {
            Ok(entries) => entries,
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(apps),
            Err(e) => return Err(format!("cannot read {}: {e}", self.apps().display())),
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                continue;
            }
            if let Some(record) = self.record(&name)? {
                apps.insert(name, record);
            }
        }
        Ok(apps)
    }

    /// The record of this app, or None when it is not installed.
    pub fn record(&self, name: &str) -> Result<Option<Record>, String> {
        let path = self.app(name).join(RECORD);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| format!("cannot read {}: {e}", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    /// Puts an app's staged folder, which holds no record, where the app
    /// lives. The folder that was there waits at `apps/.backup-<name>` until
    /// the swap is finished, and comes back if it is dropped first, or, if
    /// the process stops, at the next lock. The app's links of the old
    /// folder, `old_links`, are put back as they were with it.
    pub fn swap<'a>(
        &'a self,
        name: &str,
        staged: &Path,
        old_links: BTreeMap<String, String>,
        _lock: &Lock,
    ) -> Result<Swap<'a>, String> {
        let (app, backup) = (self.app(name), self.backup(name));
        let had_old = match fs::rename(&app, &backup) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(format!("cannot move the installed {name} aside: {e}")),
        };
        if let Err(e) = fs::rename(staged, &app) {
            if had_old {
                let _ = fs::rename(&backup, &app);
            }
            return Err(format!("cannot put {name} in place: {e}"));
        }
        Ok(Swap {
            home: self,
            name: name.to_string(),
            had_old,
            old_links,
            linked: Vec::new(),
            done: false,
        })
    }

    /// Removes the app's folder, with no link followed on the way to it.
    pub fn remove_app(&self, name: &str) -> Result<(), String> {
        if let Some(apps) = beneath::dir(&self.home, Path::new(APPS), false)? {
            apps.remove_all(name.as_ref())?;
        }
        Ok(())
    }

    /// Whether `~/.local/bin/<link>` is free for this app: nothing is there,
    /// or a link of this app's own.
    pub fn link_is_free(&self, link: &str, app: &str) -> Result<(), String> {
        let Some(bin) = beneath::dir(&self.home, Path::new(BIN), false)? else {
            return Ok(());
        };
        match bin.kind(link.as_ref()) {
            None => Ok(()),
            Some(_) if self.is_ours(&bin, link, app) => Ok(()),
            Some(_) => Err(format!(
                "{} is there already and is not {app}'s link, so it is left as it is",
                self.show(&self.bin().join(link))
            )),
        }
    }

    /// Links `~/.local/bin/<link>` to the file in the app's folder,
    /// replacing a link of the app's own in one step.
    pub fn link(&self, link: &str, app: &str, target: &str) -> Result<PathBuf, String> {
        self.link_is_free(link, app)?;
        let bin = beneath::dir(&self.home, Path::new(BIN), true)?.expect("made when missing");
        bin.symlink(link.as_ref(), &self.app(app).join(target))?;
        Ok(self.bin().join(link))
    }

    /// Removes `~/.local/bin/<link>` if it is this app's link.
    pub fn unlink(&self, link: &str, app: &str) -> Result<bool, String> {
        let Some(bin) = beneath::dir(&self.home, Path::new(BIN), false)? else {
            return Ok(false);
        };
        if !self.is_ours(&bin, link, app) {
            return Ok(false);
        }
        bin.remove_file(link.as_ref())
    }

    fn is_ours(&self, bin: &beneath::Dir, link: &str, app: &str) -> bool {
        bin.read_link(link.as_ref())
            .is_some_and(|target| target.starts_with(self.app(app)))
    }
}

/// The apps' folder, held by this process.
pub struct Lock {
    _file: File,
}

/// An app's new folder in place, and its old one kept, until `finish`
/// writes the record. Dropped before that, the old folder and the app's old
/// links come back, and the links this install made go.
pub struct Swap<'a> {
    home: &'a Home,
    name: String,
    had_old: bool,
    old_links: BTreeMap<String, String>,
    linked: Vec<String>,
    done: bool,
}

impl Swap<'_> {
    /// Links `~/.local/bin/<link>` to `target` in the new folder, undone if
    /// the swap is.
    pub fn link(&mut self, link: &str, target: &str) -> Result<PathBuf, String> {
        self.linked.push(link.to_string());
        self.home.link(link, &self.name, target)
    }

    /// Writes the record, which makes the install whole, and lets the old
    /// folder go.
    pub fn finish(mut self, record: &Record) -> Result<(), String> {
        let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())? + "\n";
        let relative = Path::new(APPS).join(&self.name);
        let folder = beneath::dir(&self.home.home, &relative, false)?
            .ok_or_else(|| format!("{}'s folder is gone", self.name))?;
        folder
            .write(RECORD.as_ref(), text.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write the install's record: {e}"))?;
        self.done = true;
        let backup = self.home.backup(&self.name);
        match fs::remove_dir_all(&backup) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("cannot remove {}: {e}", backup.display())),
            _ => Ok(()),
        }
    }
}

impl Drop for Swap<'_> {
    fn drop(&mut self) {
        if self.done {
            return;
        }
        for link in &self.linked {
            let _ = match self.old_links.get(link) {
                Some(target) => self.home.link(link, &self.name, target).map(|_| true),
                None => self.home.unlink(link, &self.name),
            };
        }
        let app = self.home.app(&self.name);
        let _ = fs::remove_dir_all(&app);
        if self.had_old {
            let _ = fs::rename(self.home.backup(&self.name), &app);
        }
    }
}

pub struct Staging {
    pub path: PathBuf,
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// What the command keeps of an install: enough to list, update, and remove
/// the app with no recipe at hand. No version: an app that updates itself
/// would make it wrong (ADR 0040).
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Record {
    pub recipe: PathBuf,
    pub origin: String,
    pub asset: String,
    pub sha256: String,
    /// Each program linked into `~/.local/bin`, and its file in the folder.
    pub links: BTreeMap<String, String>,
    /// The command that prints the app's version, its first word a link.
    pub version: Vec<String>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testdir::TestDir;

    #[test]
    fn every_path_comes_from_the_home() {
        let home = Home::at(Path::new("/home/alex"));
        assert_eq!(
            home.app("codex"),
            Path::new("/home/alex/.local/share/crowbaros/apps/codex")
        );
        assert_eq!(home.bin(), Path::new("/home/alex/.local/bin"));
        assert_eq!(home.recipes(), Path::new("/home/alex/.config/crowbaros/recipes"));
        assert_eq!(home.show(&home.bin().join("codex")), "~/.local/bin/codex");
        assert_eq!(home.show(Path::new("/usr/share")), "/usr/share");
    }

    #[test]
    fn a_link_that_is_not_the_apps_own_is_left_alone() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::create_dir_all(home.bin()).unwrap();
        fs::write(home.bin().join("codex"), "#!/bin/sh\n").unwrap();
        assert!(
            home.link("codex", "codex", "codex")
                .unwrap_err()
                .contains("is not codex's link")
        );
        assert!(!home.unlink("codex", "codex").unwrap());
        assert!(home.bin().join("codex").is_file());
        fs::remove_file(home.bin().join("codex")).unwrap();
        home.link("codex", "codex", "codex-x").unwrap();
        home.link("codex", "codex", "codex-y").unwrap();
        assert_eq!(
            fs::read_link(home.bin().join("codex")).unwrap(),
            home.app("codex").join("codex-y")
        );
        assert!(home.link("codex", "other", "x").is_err());
        assert!(home.unlink("codex", "codex").unwrap());
        assert!(fs::symlink_metadata(home.bin().join("codex")).is_err());
    }

    #[test]
    fn a_staging_folder_goes_when_dropped_and_one_left_by_a_stopped_install_goes_at_the_next_lock() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        let staging = home.staging("codex", &lock).unwrap();
        fs::write(staging.path.join("download"), "x").unwrap();
        let path = staging.path.clone();
        drop(staging);
        assert!(!path.exists());
        drop(lock);
        let left = home.apps().join(".staging-codex-1");
        fs::create_dir_all(&left).unwrap();
        let _lock = home.lock().unwrap();
        assert!(!left.exists());
    }

    fn record(version: &str) -> Record {
        Record {
            recipe: "/r/codex.toml".into(),
            origin: "o".into(),
            asset: format!("codex-{version}"),
            sha256: "0".repeat(64),
            links: BTreeMap::from([("codex".to_string(), format!("codex-{version}"))]),
            version: vec!["codex".into()],
        }
    }

    /// Stages a folder holding `version`, and swaps it in.
    fn swap_in<'a>(home: &'a Home, lock: &Lock, version: &str) -> Swap<'a> {
        let staging = home.staging("codex", lock).unwrap();
        let staged = staging.path.join("app");
        fs::create_dir_all(&staged).unwrap();
        fs::write(staged.join("version"), version).unwrap();
        let old_links = home.record("codex").unwrap().map(|r| r.links).unwrap_or_default();
        home.swap("codex", &staged, old_links, lock).unwrap()
    }

    #[test]
    fn a_finished_swap_replaces_the_app_and_leaves_one_folder() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        for version in ["1", "2"] {
            let mut swap = swap_in(&home, &lock, version);
            swap.link("codex", &format!("codex-{version}")).unwrap();
            swap.finish(&record(version)).unwrap();
        }
        assert_eq!(fs::read_to_string(home.app("codex").join("version")).unwrap(), "2");
        assert_eq!(home.record("codex").unwrap().unwrap(), record("2"));
        let mut names: Vec<_> = fs::read_dir(home.apps())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        names.sort();
        assert_eq!(names, [".lock", "codex"]);
    }

    #[test]
    fn a_swap_dropped_before_its_record_puts_back_the_app_and_its_links() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        let mut swap = swap_in(&home, &lock, "1");
        swap.link("codex", "codex-1").unwrap();
        swap.finish(&record("1")).unwrap();
        let mut swap = swap_in(&home, &lock, "2");
        swap.link("codex", "codex-2").unwrap();
        swap.link("codex-extra", "codex-2").unwrap();
        drop(swap);
        assert_eq!(fs::read_to_string(home.app("codex").join("version")).unwrap(), "1");
        assert_eq!(home.record("codex").unwrap().unwrap(), record("1"));
        assert_eq!(
            fs::read_link(home.bin().join("codex")).unwrap(),
            home.app("codex").join("codex-1")
        );
        assert!(fs::symlink_metadata(home.bin().join("codex-extra")).is_err());
        assert!(!home.backup("codex").exists());
        // A first install dropped before its record leaves nothing.
        let mut swap = {
            let staging = home.staging("other", &lock).unwrap();
            let staged = staging.path.join("app");
            fs::create_dir_all(&staged).unwrap();
            home.swap("other", &staged, BTreeMap::new(), &lock).unwrap()
        };
        swap.link("other", "x").unwrap();
        drop(swap);
        assert!(!home.app("other").exists());
        assert!(fs::symlink_metadata(home.bin().join("other")).is_err());
    }

    #[test]
    fn an_update_stopped_between_its_two_renames_is_put_right_at_the_next_lock() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        {
            let lock = home.lock().unwrap();
            let mut swap = swap_in(&home, &lock, "1");
            swap.link("codex", "codex-1").unwrap();
            swap.finish(&record("1")).unwrap();
        }
        // Stopped after the old folder was moved aside, before the new one came.
        fs::rename(home.app("codex"), home.backup("codex")).unwrap();
        drop(home.lock().unwrap());
        assert_eq!(home.record("codex").unwrap().unwrap(), record("1"));
        assert!(!home.backup("codex").exists());
        // Stopped after the new one came, before its record.
        fs::rename(home.app("codex"), home.backup("codex")).unwrap();
        fs::create_dir_all(home.app("codex")).unwrap();
        fs::write(home.app("codex").join("version"), "2").unwrap();
        drop(home.lock().unwrap());
        assert_eq!(fs::read_to_string(home.app("codex").join("version")).unwrap(), "1");
        assert_eq!(home.record("codex").unwrap().unwrap(), record("1"));
        // Stopped after the record, before the old one went.
        fs::create_dir_all(home.backup("codex")).unwrap();
        drop(home.lock().unwrap());
        assert!(!home.backup("codex").exists());
        assert_eq!(home.record("codex").unwrap().unwrap(), record("1"));
        // A first install stopped before its record leaves nothing.
        fs::create_dir_all(home.app("new")).unwrap();
        drop(home.lock().unwrap());
        assert!(!home.app("new").exists());
    }

    #[test]
    fn a_symlinked_bin_is_refused_and_what_it_holds_left_alone() {
        let dir = TestDir::new();
        let home = Home::at(&dir.path().join("home"));
        let shared = dir.path().join("shared");
        fs::create_dir_all(&shared).unwrap();
        std::os::unix::fs::symlink(home.app("codex").join("codex"), shared.join("codex")).unwrap();
        fs::create_dir_all(dir.path().join("home/.local")).unwrap();
        std::os::unix::fs::symlink(&shared, home.bin()).unwrap();
        assert!(
            home.unlink("codex", "codex")
                .unwrap_err()
                .contains("is a symbolic link")
        );
        assert!(
            home.link("codex", "codex", "codex")
                .unwrap_err()
                .contains("is a symbolic link")
        );
        assert!(fs::symlink_metadata(shared.join("codex")).is_ok());
    }
}
