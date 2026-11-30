//! Where an installed app lives in the person's home, and the record the
//! command keeps of it. Every path comes from HOME alone (ADR 0040), never
//! from the XDG variables, so it is the same for every login.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The record of an install, kept in the app's own folder, so the folder
/// and its record are put in place, and removed, as one.
pub const RECORD: &str = ".crowbar-install.json";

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
        self.home.join(".local/share/crowbaros/apps")
    }

    pub fn app(&self, name: &str) -> PathBuf {
        self.apps().join(name)
    }

    /// `~/.local/bin`, where each program a recipe names is linked.
    pub fn bin(&self) -> PathBuf {
        self.home.join(".local/bin")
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
    /// and clears what an install that was stopped partway left behind.
    pub fn lock(&self) -> Result<Lock, String> {
        let apps = self.apps();
        fs::create_dir_all(&apps).map_err(|e| format!("cannot make {}: {e}", apps.display()))?;
        let file = File::create(apps.join(".lock")).map_err(|e| format!("cannot open the apps' lock: {e}"))?;
        file.lock().map_err(|e| format!("cannot take the apps' lock: {e}"))?;
        for entry in fs::read_dir(&apps).map_err(|e| e.to_string())?.flatten() {
            if entry.file_name().to_string_lossy().starts_with(".staging-") {
                let _ = fs::remove_dir_all(entry.path());
            }
        }
        Ok(Lock { _file: file })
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

    /// Puts an app's staged folder, with its record, where the app lives,
    /// in place of what was there.
    pub fn place(&self, name: &str, staged: &Path, staging: &Staging) -> Result<(), String> {
        let app = self.app(name);
        let old = staging.path.join("old");
        let had_old = match fs::rename(&app, &old) {
            Ok(()) => true,
            Err(e) if e.kind() == ErrorKind::NotFound => false,
            Err(e) => return Err(format!("cannot move the installed {name} aside: {e}")),
        };
        if let Err(e) = fs::rename(staged, &app) {
            if had_old {
                let _ = fs::rename(&old, &app);
            }
            return Err(format!("cannot put {name} in place: {e}"));
        }
        Ok(())
    }

    /// Whether `~/.local/bin/<link>` is free for this app: nothing is there,
    /// or a link of this app's own.
    pub fn link_is_free(&self, link: &str, app: &str) -> Result<(), String> {
        let path = self.bin().join(link);
        match fs::symlink_metadata(&path) {
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
            Ok(_) if self.is_ours(&path, app) => Ok(()),
            Ok(_) => Err(format!(
                "{} is there already and is not {app}'s link, so it is left as it is",
                self.show(&path)
            )),
            Err(e) => Err(format!("cannot look at {}: {e}", self.show(&path))),
        }
    }

    /// Links `~/.local/bin/<link>` to the file in the app's folder,
    /// replacing a link of the app's own in one step.
    pub fn link(&self, link: &str, app: &str, target: &str) -> Result<PathBuf, String> {
        self.link_is_free(link, app)?;
        let bin = self.bin();
        fs::create_dir_all(&bin).map_err(|e| format!("cannot make {}: {e}", self.show(&bin)))?;
        let path = bin.join(link);
        let temporary = bin.join(format!(".{link}.crowbar-install"));
        let _ = fs::remove_file(&temporary);
        std::os::unix::fs::symlink(self.app(app).join(target), &temporary)
            .and_then(|()| fs::rename(&temporary, &path))
            .map_err(|e| format!("cannot link {}: {e}", self.show(&path)))?;
        Ok(path)
    }

    /// Removes `~/.local/bin/<link>` if it is this app's link.
    pub fn unlink(&self, link: &str, app: &str) -> Result<bool, String> {
        let path = self.bin().join(link);
        if !self.is_ours(&path, app) {
            return Ok(false);
        }
        fs::remove_file(&path).map_err(|e| format!("cannot remove {}: {e}", self.show(&path)))?;
        Ok(true)
    }

    fn is_ours(&self, path: &Path, app: &str) -> bool {
        fs::read_link(path).is_ok_and(|target| target.starts_with(self.app(app)))
    }
}

/// The apps' folder, held by this process.
pub struct Lock {
    _file: File,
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

impl Record {
    pub fn write(&self, folder: &Path) -> Result<(), String> {
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(folder.join(RECORD), text + "\n").map_err(|e| format!("cannot write the install's record: {e}"))
    }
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

    #[test]
    fn placing_an_app_replaces_the_one_installed() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        let lock = home.lock().unwrap();
        for version in ["1", "2"] {
            let staging = home.staging("codex", &lock).unwrap();
            let staged = staging.path.join("app");
            fs::create_dir_all(&staged).unwrap();
            fs::write(staged.join("version"), version).unwrap();
            home.place("codex", &staged, &staging).unwrap();
        }
        assert_eq!(fs::read_to_string(home.app("codex").join("version")).unwrap(), "2");
        let names: Vec<_> = fs::read_dir(home.apps())
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names.len(), 2, "{names:?}");
    }
}
