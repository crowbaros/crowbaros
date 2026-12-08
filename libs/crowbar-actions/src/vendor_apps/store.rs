//! Where an installed app lives in the person's home, and the record the
//! command keeps of it. Every path comes from HOME alone (ADR 0040), never
//! from the XDG variables, so it is the same for every login.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::vendor_apps::beneath;
use crate::vendor_apps::checksum::{Algorithm, Expected};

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

/// The app's folder, as it is made in a staging folder before it is put in
/// place.
pub const STAGED: &str = "app";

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

    pub fn at(home: &Path) -> Home {
        Home { home: home.into() }
    }

    /// The home itself.
    pub fn root(&self) -> &Path {
        &self.home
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

    /// `~/.local/share/applications`, where an app's launcher entry goes.
    pub fn applications(&self) -> PathBuf {
        self.home.join(".local/share/applications")
    }

    /// `~/.local/share/icons`, where an app's icons go.
    pub fn icons(&self) -> PathBuf {
        self.home.join(".local/share/icons")
    }

    /// A path inside the home, given relative to it.
    pub fn join(&self, relative: &Path) -> PathBuf {
        self.home.join(relative)
    }

    /// A path relative to the home, or None when it is outside it.
    pub fn relative(&self, path: &Path) -> Option<PathBuf> {
        path.strip_prefix(&self.home).ok().map(Path::to_path_buf)
    }

    /// `~/.config/crowbaros/recipes`, where the person's own recipes are.
    pub fn recipes(&self) -> PathBuf {
        self.home.join(".config/crowbaros/recipes")
    }

    /// Writes a person's recipe atomically into `~/.config/crowbaros/recipes/<name>.toml`,
    /// refusing any symlink on the way or at the destination.
    pub fn write_recipe(&self, name: &str, toml: &str) -> Result<PathBuf, String> {
        crate::vendor_apps::recipe::check_name(name)?;
        let dir = beneath::dir(&self.home, Path::new(".config/crowbaros/recipes"), true)?.expect("made when missing");
        let file = format!("{name}.toml");
        if let Some(kind) = dir.kind(file.as_ref())
            && kind != beneath::Kind::File
        {
            return Err(format!(
                "refusing to replace {} because it is not a regular file",
                self.recipes().join(&file).display()
            ));
        }
        dir.write(file.as_ref(), toml.as_bytes(), 0o644)?;
        Ok(self.recipes().join(file))
    }

    /// A path from the home, which must stay in it: its folder, and its name.
    fn in_home<'a>(&self, path: &'a str) -> Result<(&'a Path, &'a std::ffi::OsStr), String> {
        let relative = Path::new(path);
        let plain = relative
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)));
        match relative.file_name() {
            Some(name) if plain && !path.is_empty() => Ok((relative.parent().unwrap_or(Path::new("")), name)),
            _ => Err(format!("{path:?} is not a path in the home")),
        }
    }

    /// Whether anything, even a link that leads nowhere, is at this path
    /// from the home. A folder on the way that is a link is refused.
    pub fn exists(&self, path: &str) -> Result<bool, String> {
        let (folder, name) = self.in_home(path)?;
        Ok(beneath::dir(&self.home, folder, false)?.is_some_and(|dir| dir.kind(name).is_some()))
    }

    /// Removes what an install step made, at this path from the home: a
    /// folder with all it holds, or a file or a link, never what a link
    /// leads to, and nothing beneath a folder on the way that is a link.
    /// The path must be one a step may make (`check_creates`), whatever a
    /// record says. Whether there was anything.
    pub fn remove(&self, path: &str) -> Result<bool, String> {
        crate::vendor_apps::recipe::check_creates(path)?;
        let (folder, name) = self.in_home(path)?;
        let Some(dir) = beneath::dir(&self.home, folder, false)? else {
            return Ok(false);
        };
        dir.remove_all(name)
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
    /// staging folder goes, with what its vendor's install step had made;
    /// an app whose new folder was not finished gets back the folder it
    /// had; and a folder with no record and no earlier one to go back to
    /// goes.
    pub fn lock(&self) -> Result<Lock, String> {
        // Made, and opened, with no link followed on the way, the lock too.
        let file = self.apps_dir()?.open_file(".lock".as_ref())?;
        file.lock().map_err(|e| format!("cannot take the apps' lock: {e}"))?;
        let apps = self.apps();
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
        for app in crate::vendor_apps::journal::journals(&names) {
            crate::vendor_apps::journal::recover(self, &app)?;
        }
        for name in &names {
            let Some(app) = name.strip_prefix(BACKUP) else {
                continue;
            };
            if crate::vendor_apps::recipe::check_name(app).is_err() {
                crate::vendor_apps::emit_err_line(&format!(
                    "crowbar-install: {name} is not an app's set-aside folder, so it is left as it is"
                ));
            } else if crate::vendor_apps::journal::kept(self, app) {
                // The journal kept is what decides for this app, next time.
            } else if self.backup(app).exists() {
                self.recover(app)?;
            }
        }
        for name in &names {
            if name.starts_with('.') || !apps.join(name).is_dir() || apps.join(name).join(RECORD).exists() {
                continue;
            }
            if crate::vendor_apps::recipe::check_name(name).is_err() {
                crate::vendor_apps::emit_err_line(&format!(
                    "crowbar-install: {name} is not an app's folder, so it is left as it is"
                ));
            } else if crate::vendor_apps::journal::kept(self, name) {
                // The journal kept is what decides for this app, next time.
            } else if let Err(e) = self.remove_app(name) {
                crate::vendor_apps::emit_err_line(&format!("crowbar-install: {e}"));
            }
        }
        Ok(Lock { _file: file })
    }

    /// After a swap that was stopped: the new folder, if it has its record,
    /// stays, and the old one goes; else the old one comes back.
    fn recover(&self, name: &str) -> Result<(), String> {
        crate::vendor_apps::recipe::check_name(name)?;
        let (app, backup) = (self.app(name), self.backup(name));
        if app.join(RECORD).exists() {
            // The install is whole; what it set aside going is tidying, and
            // the next run tries again.
            if let Err(e) = self.drop_backup(name) {
                crate::vendor_apps::emit_err_line(&format!(
                    "crowbar-install: {name} is installed, but {e}; the next run tries again"
                ));
            }
            return Ok(());
        }
        match fs::remove_dir_all(&app) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(format!("cannot remove {}: {e}", app.display())),
            _ => {}
        }
        fs::rename(&backup, &app).map_err(|e| format!("cannot put back {name}'s folder: {e}"))?;
        crate::vendor_apps::emit_out_line(&format!(
            "{name}'s last install was stopped partway, so the one before it is back in place."
        ));
        Ok(())
    }

    pub fn backup(&self, name: &str) -> PathBuf {
        self.apps().join(format!("{BACKUP}{name}"))
    }

    /// The apps' folder, opened, and made if missing, with no link followed.
    pub fn apps_dir(&self) -> Result<beneath::Dir, String> {
        Ok(beneath::dir(&self.home, Path::new(APPS), true)?.expect("made when missing"))
    }

    /// Puts an app's staged folder, which holds no record, where the app
    /// lives. The folder that was there waits at `apps/.backup-<name>`.
    pub fn swap_in(&self, name: &str, staged: &Path) -> Result<(), String> {
        crate::vendor_apps::recipe::check_name(name)?;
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
        Ok(())
    }

    /// Undoes `swap_in`: the folder set aside comes back; with none, a
    /// folder that has no record goes.
    pub fn put_back(&self, name: &str) -> Result<(), String> {
        crate::vendor_apps::recipe::check_name(name)?;
        let apps = self.apps_dir()?;
        let backup = format!("{BACKUP}{name}");
        if apps.kind(backup.as_ref()).is_some() {
            apps.remove_all(name.as_ref())?;
            apps.rename(backup.as_ref(), name.as_ref())
        } else if !self.app(name).join(RECORD).exists() {
            apps.remove_all(name.as_ref()).map(|_| ())
        } else {
            Ok(())
        }
    }

    /// Removes the folder `swap_in` set aside.
    pub fn drop_backup(&self, name: &str) -> Result<(), String> {
        crate::vendor_apps::recipe::check_name(name)?;
        let backup = self.backup(name);
        match fs::remove_dir_all(&backup) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("cannot remove {}: {e}", backup.display())),
            _ => Ok(()),
        }
    }

    /// Writes the app's record in its folder, in one step.
    pub fn write_record(&self, name: &str, record: &Record) -> Result<(), String> {
        let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())? + "\n";
        let relative = Path::new(APPS).join(name);
        let folder = beneath::dir(&self.home, &relative, false)?.ok_or_else(|| format!("{name}'s folder is gone"))?;
        folder
            .write(RECORD.as_ref(), text.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write the install's record: {e}"))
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

    /// Removes the app's folder, with no link followed on the way to it.
    pub fn remove_app(&self, name: &str) -> Result<(), String> {
        crate::vendor_apps::recipe::check_name(name)?;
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

    /// Whether the link `name` in `bin` is this app's: one into its folder.
    pub fn link_is_ours(&self, bin: &beneath::Dir, name: &std::ffi::OsStr, app: &str) -> bool {
        bin.read_link(name)
            .is_some_and(|target| target.starts_with(self.app(app)))
    }

    /// Whether `~/.local/bin/<link>` is this app's link.
    pub fn owns_link(&self, link: &str, app: &str) -> Result<bool, String> {
        Ok(beneath::dir(&self.home, Path::new(BIN), false)?.is_some_and(|bin| self.is_ours(&bin, link, app)))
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
    /// The SHA-256 of the file installed.
    pub sha256: String,
    /// Its SHA-512. A record written before these were kept has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    /// Each program linked into `~/.local/bin`, and its file in the folder.
    pub links: BTreeMap<String, String>,
    /// The command that prints the app's version, its first word a link or
    /// a program in `~/.local/bin` the vendor's install step made. An
    /// AppImage names none: its version is read from the AppImage.
    pub version: Vec<String>,
    /// What the vendor's install step made, as paths from the home.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub creates: Vec<String>,
    /// The install that wrote this record, as its journal names it: the
    /// record of an install that was stopped is told from the one before.
    #[serde(default)]
    pub install_id: String,
    /// For an AppImage, the file in the app's folder and its launcher entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub appimage: Option<AppImageRecord>,
    /// The launcher entry and icons written for the app, each relative to
    /// the home, so removing the app takes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub desktop: Vec<PathBuf>,
    /// For a Debian package (which never updates itself), the full Debian
    /// version installed from the apt index, including epoch and revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deb_version: Option<String>,
    /// Expanded root commands to run behind one ask when this app is removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub root_remove: Vec<crate::vendor_apps::recipe::RootCommand>,
}

impl Record {
    /// Whether the file installed is `asset`, with the checksum expected.
    /// A record from before SHA-512s were kept has none, so a file checked
    /// against one is never taken for it.
    pub fn is_file(&self, asset: &str, expected: &Expected) -> bool {
        let hex = match expected.algorithm {
            Algorithm::Sha256 => Some(self.sha256.as_str()),
            Algorithm::Sha512 => self.sha512.as_deref(),
        };
        self.asset == asset && hex == Some(expected.hex.as_str())
    }
}

/// An AppImage as installed: its file name in the app's folder, and the
/// name of the launcher entry inside it that gives its version.
#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct AppImageRecord {
    pub file: String,
    pub entry: String,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::vendor_apps::testdir::TestDir;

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
    fn removing_a_path_in_the_home_never_follows_a_link_or_leaves_the_home() {
        let dir = TestDir::new();
        let home = Home::at(&dir.path().join("home"));
        let kept = dir.path().join("kept");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("file"), "x").unwrap();
        fs::create_dir_all(dir.path().join("home/.local/share/tool/versions")).unwrap();
        fs::create_dir_all(dir.path().join("home/.local/bin")).unwrap();
        std::os::unix::fs::symlink(&kept, dir.path().join("home/.local/bin/tool")).unwrap();
        assert!(home.exists(".local/bin/tool").unwrap());
        assert!(home.remove(".local/bin/tool").unwrap());
        assert!(home.remove(".local/share/tool").unwrap());
        assert!(!home.remove(".local/share/tool").unwrap());
        assert!(!home.exists(".local/share/tool").unwrap());
        assert!(kept.join("file").is_file());
        for outside in ["../kept", "/tmp", "", ".local/../../kept"] {
            assert!(home.remove(outside).is_err(), "{outside}");
        }
        assert!(kept.join("file").is_file());
    }

    #[test]
    fn a_record_is_the_file_expected_only_by_the_checksum_of_the_kind_expected() {
        let mut record = crate::vendor_apps::journal::tests::record("1");
        let sha256 = Expected::sha256("0".repeat(64), String::new());
        let sha512 = Expected {
            algorithm: Algorithm::Sha512,
            hex: "5".repeat(128),
            source: String::new(),
        };
        assert!(record.is_file("codex-1", &sha256));
        assert!(!record.is_file("codex-2", &sha256));
        // A record from before SHA-512s were kept is never taken for a file
        // checked against one.
        assert!(!record.is_file("codex-1", &sha512));
        record.sha512 = Some("5".repeat(128));
        assert!(record.is_file("codex-1", &sha512));
        let old: Record = serde_json::from_str(
            &serde_json::to_string(&record)
                .unwrap()
                .replace(&format!(r#","sha512":"{}""#, "5".repeat(128)), ""),
        )
        .unwrap();
        assert_eq!(old.sha512, None);
    }

    #[test]
    fn a_lock_that_is_a_link_is_refused_and_what_it_leads_to_left_as_it_is() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        fs::create_dir_all(home.apps()).unwrap();
        fs::write(dir.path().join("precious"), "kept").unwrap();
        std::os::unix::fs::symlink(dir.path().join("precious"), home.apps().join(".lock")).unwrap();
        let error = home.lock().err().unwrap();
        assert!(error.contains(".lock"), "{error}");
        assert_eq!(fs::read_to_string(dir.path().join("precious")).unwrap(), "kept");
    }

    #[test]
    fn a_backup_with_no_journal_is_put_back_or_dropped_by_the_next_lock() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        drop(home.lock().unwrap());
        fs::create_dir_all(home.backup("codex")).unwrap();
        fs::write(home.backup("codex").join(RECORD), "{}").unwrap();
        drop(home.lock().unwrap());
        assert!(home.app("codex").join(RECORD).exists());
        assert!(!home.backup("codex").exists());
        fs::create_dir_all(home.backup("codex")).unwrap();
        drop(home.lock().unwrap());
        assert!(!home.backup("codex").exists());
        assert!(home.app("codex").join(RECORD).exists());
        // A folder with no record and nothing to go back to goes.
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

    #[test]
    fn a_name_that_is_not_an_app_s_is_never_followed_out_of_the_apps_folder() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        drop(home.lock().unwrap());
        let crowbaros = dir.path().join(".local/share/crowbaros");
        fs::write(crowbaros.join("keep"), "kept").unwrap();
        for file in [".journal-...json", ".journal-.json"] {
            fs::write(home.apps().join(file), "{\"id\":\"x\",\"entries\":[]}").unwrap();
        }
        for folder in [".backup-..", ".backup-"] {
            fs::create_dir_all(home.apps().join(folder)).unwrap();
        }
        drop(home.lock().unwrap());
        assert_eq!(fs::read_to_string(crowbaros.join("keep")).unwrap(), "kept");
        assert!(home.apps().join(".lock").exists());
        for name in [".journal-...json", ".journal-.json", ".backup-..", ".backup-"] {
            assert!(
                home.apps().join(name).exists(),
                "{name} is left for the person to look at"
            );
        }
    }

    #[test]
    fn a_set_aside_folder_that_cannot_be_removed_does_not_stop_the_lock() {
        let dir = TestDir::new();
        let home = Home::at(dir.path());
        drop(home.lock().unwrap());
        fs::create_dir_all(home.app("codex")).unwrap();
        fs::write(home.app("codex").join(RECORD), "{}").unwrap();
        // Something at the set-aside name that removing a folder cannot take.
        fs::write(home.backup("codex"), "not a folder").unwrap();
        drop(home.lock().unwrap());
        assert!(home.app("codex").join(RECORD).exists());
        // And a folder with one of its own made read-only, for an account
        // that is not root.
        fs::remove_file(home.backup("codex")).unwrap();
        fs::create_dir_all(home.backup("codex").join("sub/inner")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home.backup("codex").join("sub"), fs::Permissions::from_mode(0o555)).unwrap();
        let lock = home.lock();
        let _ = fs::set_permissions(home.backup("codex").join("sub"), fs::Permissions::from_mode(0o755));
        assert!(lock.is_ok());
    }
}
