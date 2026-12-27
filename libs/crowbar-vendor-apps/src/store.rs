//! Where an installed app lives in the person's home, and the record the
//! command keeps of it. Every path comes from HOME alone, never
//! from the XDG variables, so it is the same for every login.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crowbar_actions::apps::{PERSONAL_BIN, PERSONAL_ICONS};
use crowbar_actions::error::ActionError;
use crowbar_actions::vendor_apps::catalog::{APPS_FOLDER, INSTALL_RECORD, Machine, SETUP_NOTE, own_recipes_folder};
use crowbar_actions::vendor_apps::recipe::{AppKind, Entry, TakenFrom, VoidApp};
use crowbar_ipc::root_helper::is_valid_xbps_package_name;
use serde::{Deserialize, Serialize};

use crate::beneath;
use crate::digest::{Algorithm, Expected};
use crate::output::Output;

/// Where an app's installed folder waits while a new one takes its place,
/// `apps/.backup-<name>`, until the new one's record is written.
pub(crate) const BACKUP: &str = ".backup-";

/// The paths from the home of a person's recipe and of the icon beside it.
pub(crate) fn recipe_files(name: &str) -> [String; 3] {
    let folder = own_recipes_folder();
    ["toml", "svg", "png"].map(|extension| format!("{}/{name}.{extension}", folder.display()))
}

pub(crate) const DOWNLOAD: &str = ".download-";
pub(crate) const UNPACKED: &str = ".unpacked-";

const ADDED_PACKAGES: &str = ".packages.json";

pub(crate) type AddedPackages = BTreeMap<String, BTreeSet<String>>;

pub(crate) type SetUpApps = BTreeMap<String, SetUp>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SetUp {
    #[serde(default)]
    pub(crate) services: BTreeSet<String>,
    #[serde(default)]
    pub(crate) commands_ran: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(crate) unfinished: bool,
}

/// The app's folder, as it is made in a staging folder before it is put in
/// place.
pub(crate) const STAGED: &str = "app";

fn read_added_packages(apps: &beneath::Dir) -> Result<AddedPackages, String> {
    let Some(file) = apps.open_to_read(ADDED_PACKAGES.as_ref())? else {
        return Ok(AddedPackages::new());
    };
    let added: AddedPackages = beneath::read_json(file)?;
    match added.values().flatten().find(|name| !is_valid_xbps_package_name(name)) {
        Some(name) => Err(format!("{name:?} is not a Void package's name")),
        None => Ok(added),
    }
}

fn write_or_remove(alone: &beneath::Dir, file: &str, kept: &impl Serialize, is_empty: bool) -> Result<(), String> {
    if is_empty {
        return alone.remove_file(file.as_ref()).map(|_| ());
    }
    let text = serde_json::to_string_pretty(kept).map_err(|e| e.to_string())? + "\n";
    alone.write(file.as_ref(), text.as_bytes(), 0o644)
}

pub(crate) struct Home {
    home: PathBuf,
    system: PathBuf,
}

impl Home {
    pub(crate) fn from_env() -> Result<Home, ActionError> {
        let home = std::env::var_os("HOME")
            .map(PathBuf::from)
            .filter(|home| home.is_absolute())
            .ok_or_else(|| ActionError::unavailable("HOME is not set to a folder's full path"))?;
        let Machine { home, system } = Machine::of(home);
        let home = Home { home, system };
        crowbar_actions::visible_settings(crowbar_fs::person_config_dir(&home.home))?;
        Ok(home)
    }

    #[cfg(test)]
    pub(crate) fn at(home: &Path) -> Home {
        Home {
            home: home.into(),
            system: "/".into(),
        }
    }

    #[cfg(test)]
    pub(crate) fn on_system(&self, system: &Path) -> Home {
        Home {
            home: self.home.clone(),
            system: system.into(),
        }
    }

    /// The home itself.
    pub(crate) fn root(&self) -> &Path {
        &self.home
    }

    pub(crate) fn machine(&self) -> Machine {
        Machine {
            home: self.home.clone(),
            system: self.system.clone(),
        }
    }

    /// `~/.local/share/crowbaros/apps`, which holds a folder for each app.
    pub(crate) fn apps(&self) -> PathBuf {
        self.home.join(APPS_FOLDER)
    }

    pub(crate) fn app(&self, name: &str) -> PathBuf {
        self.apps().join(name)
    }

    /// `~/.local/bin`, where each program a recipe names is linked.
    pub(crate) fn bin(&self) -> PathBuf {
        self.home.join(PERSONAL_BIN)
    }

    /// `~/.local/share/applications`, where an app's launcher entry goes.
    pub(crate) fn applications(&self) -> PathBuf {
        crowbar_actions::apps::personal_application_dir_in(&self.home)
    }

    /// `~/.local/share/icons`, where an app's icons go.
    pub(crate) fn icons(&self) -> PathBuf {
        self.home.join(PERSONAL_ICONS)
    }

    /// A path inside the home, given relative to it.
    pub(crate) fn join(&self, relative: &Path) -> PathBuf {
        self.home.join(relative)
    }

    /// A path relative to the home, or None when it is outside it.
    pub(crate) fn relative(&self, path: &Path) -> Option<PathBuf> {
        path.strip_prefix(&self.home).ok().map(Path::to_path_buf)
    }

    /// `~/.config/crowbaros/recipes`, where the person's own recipes are.
    pub(crate) fn recipes(&self) -> PathBuf {
        self.home.join(own_recipes_folder())
    }

    /// Writes a person's recipe atomically into `~/.config/crowbaros/recipes/<name>.toml`,
    /// refusing any symlink on the way or at the destination.
    pub(crate) fn write_recipe(&self, name: &str, toml: &str) -> Result<PathBuf, String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
        let dir = beneath::ensure_dir(&self.home, &own_recipes_folder())?;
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

    pub(crate) fn remove_recipe(&self, name: &str) -> Result<(), String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
        let Some(dir) = beneath::dir(&self.home, &own_recipes_folder(), false)? else {
            return Ok(());
        };
        let recipe = format!("{name}.toml");
        if dir
            .kind(recipe.as_ref())
            .is_some_and(|kind| kind != beneath::Kind::File)
        {
            return Err(format!(
                "{} is not a file of its own, so it is left as it is",
                self.show(&self.recipes().join(recipe))
            ));
        }
        for file in [recipe, format!("{name}.svg"), format!("{name}.png")] {
            if dir.kind(file.as_ref()) == Some(beneath::Kind::File) {
                dir.remove_file(file.as_ref())?;
            }
        }
        Ok(())
    }

    /// A path from the home, which must stay in it: its folder, and its name.
    pub(crate) fn in_home<'a>(&self, path: &'a str) -> Result<(&'a Path, &'a std::ffi::OsStr), String> {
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
    pub(crate) fn exists(&self, path: &str) -> Result<bool, String> {
        let (folder, name) = self.in_home(path)?;
        Ok(beneath::dir(&self.home, folder, false)?.is_some_and(|dir| dir.kind(name).is_some()))
    }

    /// Removes what an install step made, at this path from the home: a
    /// folder with all it holds, or a file or a link, never what a link
    /// leads to, and nothing beneath a folder on the way that is a link.
    /// The path must be one a step may make (`check_creates`), whatever a
    /// record says. Whether there was anything.
    pub(crate) fn remove(&self, path: &str, links: &mut crate::launcher::Links) -> Result<bool, String> {
        crowbar_actions::vendor_apps::recipe::check_creates(path)?;
        let (folder, name) = self.in_home(path)?;
        let Some(dir) = beneath::dir(&self.home, folder, false)? else {
            return Ok(false);
        };
        let removed = dir.remove_all(name)?;
        links.changed(Path::new(path), dir);
        Ok(removed)
    }

    /// A path as the person reads it, with `~` for their home.
    pub(crate) fn show(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) if rest.as_os_str().is_empty() => "~".into(),
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    /// Holds the apps' folder for this process alone until the lock is
    /// dropped.
    pub(crate) fn hold(&self) -> Result<Lock, String> {
        let file = self.apps_dir()?.open_file(".lock".as_ref())?;
        file.lock().map_err(|e| format!("cannot take the apps' lock: {e}"))?;
        Ok(Lock { _file: file })
    }

    pub(crate) fn hold_if_free(&self) -> Result<Option<Lock>, String> {
        let file = self.apps_dir()?.open_file(".lock".as_ref())?;
        match file.try_lock() {
            Ok(()) => Ok(Some(Lock { _file: file })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(e)) => Err(format!("cannot take the apps' lock: {e}")),
        }
    }

    pub(crate) fn download(&self, name: &str) -> PathBuf {
        self.apps().join(format!("{DOWNLOAD}{name}-{}", std::process::id()))
    }

    pub(crate) fn unpacked(&self, name: &str) -> PathBuf {
        self.apps().join(format!("{UNPACKED}{name}-{}", std::process::id()))
    }

    pub(crate) fn added_packages(&self) -> Result<AddedPackages, String> {
        let Some(apps) = beneath::dir(&self.home, Path::new(APPS_FOLDER), false)? else {
            return Ok(AddedPackages::new());
        };
        self.added_packages_in(&apps)
    }

    pub(crate) fn added_packages_in(&self, apps: &beneath::Dir) -> Result<AddedPackages, String> {
        let file = self.show(&self.apps().join(ADDED_PACKAGES));
        read_added_packages(apps).map_err(|e| format!("cannot read {file}: {e}"))
    }

    pub(crate) fn set_up(&self) -> Result<SetUpApps, String> {
        match beneath::dir(&self.home, Path::new(APPS_FOLDER), false)? {
            Some(apps) => self.set_up_in(&apps),
            None => Ok(SetUpApps::new()),
        }
    }

    pub(crate) fn since_set_up_changed(&self) -> Option<Duration> {
        let written = |path: &Path| std::fs::metadata(path).and_then(|about| about.modified());
        let written = written(&self.apps().join(SETUP_NOTE)).or_else(|_| written(&self.apps()));
        Some(written.ok()?.elapsed().unwrap_or(Duration::ZERO))
    }

    fn set_up_in(&self, apps: &beneath::Dir) -> Result<SetUpApps, String> {
        let unread = |e: String| format!("cannot read {}: {e}", self.show(&self.apps().join(SETUP_NOTE)));
        let file = apps.open_to_read(SETUP_NOTE.as_ref()).map_err(unread)?;
        file.map_or_else(|| Ok(SetUpApps::new()), |file| beneath::read_json(file).map_err(unread))
    }

    pub(crate) fn change_set_up(&self, change: impl FnOnce(&mut SetUpApps)) -> Result<(), String> {
        let alone = self.apps_alone()?;
        let before = self.set_up_in(&alone)?;
        let mut apps = before.clone();
        change(&mut apps);
        apps.retain(|_, app| *app != SetUp::default());
        if apps == before {
            return Ok(());
        }
        write_or_remove(&alone, SETUP_NOTE, &apps, apps.is_empty())
    }

    pub(crate) fn apps_alone(&self) -> Result<beneath::Dir, String> {
        let apps = self.apps_dir()?;
        apps.hold()?;
        Ok(apps)
    }

    pub(crate) fn change_added_packages<T>(
        &self,
        change: impl FnOnce(&beneath::Dir, &mut AddedPackages) -> Result<T, String>,
    ) -> Result<T, String> {
        let alone = self.apps_alone()?;
        let before = self.added_packages_in(&alone)?;
        let mut added = before.clone();
        let answer = change(&alone, &mut added)?;
        added.retain(|_, packages| !packages.is_empty());
        if added == before {
            return Ok(answer);
        }
        write_or_remove(&alone, ADDED_PACKAGES, &added, added.is_empty())?;
        Ok(answer)
    }

    /// After a swap that was stopped: the new folder, if it has its record,
    /// stays, and the old one goes; else the old one comes back.
    pub(crate) fn recover(&self, name: &str, out: &Output<'_>) -> Result<(), String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
        let (app, backup) = (self.app(name), self.backup(name));
        if app.join(INSTALL_RECORD).exists() {
            // Backup cleanup after a committed record is best-effort; retry on the next run.
            if let Err(e) = self.drop_backup(name) {
                out.err_line(&format!(
                    "crowbar vendor-apps: {name} is installed, but {e}; the next run tries again"
                ));
            }
            return Ok(());
        }
        match fs::remove_dir_all(&app) {
            Err(e) if e.kind() != ErrorKind::NotFound => return Err(format!("cannot remove {}: {e}", app.display())),
            _ => {}
        }
        fs::rename(&backup, &app).map_err(|e| format!("cannot put back {name}'s folder: {e}"))?;
        out.out_line(&format!(
            "{name}'s last install was stopped partway, so the one before it is back in place."
        ));
        Ok(())
    }

    pub(crate) fn backup(&self, name: &str) -> PathBuf {
        self.apps().join(format!("{BACKUP}{name}"))
    }

    /// The apps' folder, opened, and made if missing, with no link followed.
    pub(crate) fn apps_dir(&self) -> Result<beneath::Dir, String> {
        beneath::ensure_dir(&self.home, Path::new(APPS_FOLDER))
    }

    /// Puts an app's staged folder, which holds no record, where the app
    /// lives. The folder that was there waits at `apps/.backup-<name>`.
    pub(crate) fn swap_in(&self, name: &str, staged: &Path) -> Result<(), String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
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
    pub(crate) fn put_back(&self, name: &str) -> Result<(), String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
        let apps = self.apps_dir()?;
        let backup = format!("{BACKUP}{name}");
        if apps.kind(backup.as_ref()).is_some() {
            apps.remove_all(name.as_ref())?;
            apps.rename(backup.as_ref(), name.as_ref())
        } else if !self.app(name).join(INSTALL_RECORD).exists() {
            apps.remove_all(name.as_ref()).map(|_| ())
        } else {
            Ok(())
        }
    }

    /// Removes the folder `swap_in` set aside.
    pub(crate) fn drop_backup(&self, name: &str) -> Result<(), String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
        let backup = self.backup(name);
        match fs::remove_dir_all(&backup) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(format!("cannot remove {}: {e}", backup.display())),
            _ => Ok(()),
        }
    }

    /// Writes the app's record in its folder, in one step.
    pub(crate) fn write_record(&self, name: &str, record: &Record) -> Result<(), String> {
        let text = serde_json::to_string_pretty(record).map_err(|e| e.to_string())? + "\n";
        let relative = Path::new(APPS_FOLDER).join(name);
        let folder = beneath::dir(&self.home, &relative, false)?.ok_or_else(|| format!("{name}'s folder is gone"))?;
        folder
            .write(INSTALL_RECORD.as_ref(), text.as_bytes(), 0o644)
            .map_err(|e| format!("cannot write the install's record: {e}"))
    }

    /// A folder to download and unpack into before anything is put in
    /// place. Dropped, it is removed with all it holds.
    pub(crate) fn staging(&self, name: &str, _lock: &Lock) -> Result<Staging, String> {
        let path = self.apps().join(format!(".staging-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(&path).map_err(|e| format!("cannot make {}: {e}", path.display()))?;
        Ok(Staging { path })
    }

    /// Each installed app's record, by name.
    pub(crate) fn installed(&self) -> Result<BTreeMap<String, Record>, String> {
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

    /// The name of each installed app, whether or not its record can be read.
    pub(crate) fn installed_names(&self) -> Vec<String> {
        let entries = fs::read_dir(self.apps()).into_iter().flatten().flatten();
        let names = entries.filter_map(|entry| entry.file_name().into_string().ok());
        let is_installed = |name: &String| !name.starts_with('.') && self.app(name).join(INSTALL_RECORD).is_file();
        let mut names: Vec<String> = names.filter(is_installed).collect();
        names.sort();
        names
    }

    /// The record of this app, or None when it is not installed.
    pub(crate) fn record(&self, name: &str) -> Result<Option<Record>, String> {
        let path = self.app(name).join(INSTALL_RECORD);
        match fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text)
                .map(Some)
                .map_err(|e| format!("cannot read {}: {e}", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(None),
            Err(e) => Err(format!("cannot read {}: {e}", path.display())),
        }
    }

    pub(crate) fn is_gone(&self, name: &str) -> bool {
        let is_absent = |path: PathBuf| matches!(fs::symlink_metadata(path), Err(e) if e.kind() == ErrorKind::NotFound);
        is_absent(self.app(name)) && is_absent(self.backup(name))
    }

    /// Removes the app's folder, with no link followed on the way to it.
    pub(crate) fn remove_app(&self, name: &str) -> Result<(), String> {
        crowbar_actions::vendor_apps::recipe::check_name(name)?;
        if let Some(apps) = beneath::dir(&self.home, Path::new(APPS_FOLDER), false)? {
            apps.remove_all(name.as_ref())?;
        }
        Ok(())
    }

    /// Whether `~/.local/bin/<link>` is free for this app: nothing is there,
    /// or a link of this app's own.
    pub(crate) fn link_is_free(&self, link: &str, app: &str) -> Result<(), String> {
        let Some(bin) = beneath::dir(&self.home, Path::new(PERSONAL_BIN), false)? else {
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
    pub(crate) fn link(&self, link: &str, app: &str, target: &str) -> Result<PathBuf, String> {
        self.link_is_free(link, app)?;
        let bin = beneath::ensure_dir(&self.home, Path::new(PERSONAL_BIN))?;
        bin.symlink(link.as_ref(), &self.app(app).join(target))?;
        Ok(self.bin().join(link))
    }

    /// Removes `~/.local/bin/<link>` if it is this app's link.
    pub(crate) fn unlink(&self, link: &str, app: &str) -> Result<bool, String> {
        let Some(bin) = beneath::dir(&self.home, Path::new(PERSONAL_BIN), false)? else {
            return Ok(false);
        };
        if !self.is_ours(&bin, link, app) {
            return Ok(false);
        }
        bin.remove_file(link.as_ref())
    }

    /// Whether the link `name` in `bin` is this app's: one into its folder.
    pub(crate) fn link_is_ours(&self, bin: &beneath::Dir, name: &std::ffi::OsStr, app: &str) -> bool {
        bin.read_link(name)
            .is_some_and(|target| target.starts_with(self.app(app)))
    }

    /// Whether `~/.local/bin/<link>` is this app's link.
    pub(crate) fn owns_link(&self, link: &str, app: &str) -> Result<bool, String> {
        Ok(beneath::dir(&self.home, Path::new(PERSONAL_BIN), false)?.is_some_and(|bin| self.is_ours(&bin, link, app)))
    }

    fn is_ours(&self, bin: &beneath::Dir, link: &str, app: &str) -> bool {
        bin.read_link(link.as_ref())
            .is_some_and(|target| target.starts_with(self.app(app)))
    }
}

/// The apps' folder, held by this process.
pub(crate) struct Lock {
    _file: File,
}

pub(crate) struct Staging {
    pub(crate) path: PathBuf,
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}

/// What the command keeps of an install: enough to list, update, and remove
/// the app with no recipe at hand. No version: an app that updates itself
/// would make it wrong.
#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub(crate) struct Record {
    pub(crate) recipe: PathBuf,
    pub(crate) origin: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) taken_from: Option<TakenFrom>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) revision: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) web: Option<String>,
    /// The recipe of an installed Void app, of which nothing is written: XBPS
    /// says that it is there.
    #[serde(skip)]
    pub(crate) void: Option<Box<Entry>>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) asset: String,
    /// The SHA-256 of the file installed.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub(crate) sha256: String,
    /// Its SHA-512. A record written before these were kept has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sha512: Option<String>,
    /// Each program linked into `~/.local/bin`, and its file in the folder.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) links: BTreeMap<String, String>,
    /// The command that prints the app's version, its first word a link or
    /// a program in `~/.local/bin` the vendor's install step made. An
    /// AppImage names none: its version is read from the AppImage.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) version: Vec<String>,
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub(crate) version_env: BTreeMap<String, String>,
    /// What the vendor's install step made, as paths from the home.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) creates: Vec<String>,
    /// The install that wrote this record, as its journal names it: the
    /// record of an install that was stopped is told from the one before.
    #[serde(default)]
    pub(crate) install_id: String,
    /// For an AppImage, the file in the app's folder and its launcher entry.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) appimage: Option<AppImageRecord>,
    /// The launcher entry and icons written for the app, each relative to
    /// the home, so removing the app takes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) desktop: Vec<PathBuf>,
    /// For a Debian package (which never updates itself), the full Debian
    /// version installed from the apt index, including epoch and revision.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) deb_version: Option<String>,
    /// Expanded root commands to run behind one ask when this app is removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) root_remove: Vec<crowbar_actions::vendor_apps::recipe::RootCommand>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) packages: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) system: Option<String>,
    /// What removing the app runs first, and what the app keeps of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) removal: Option<crowbar_actions::vendor_apps::recipe::Removal>,
}

impl Record {
    pub(crate) fn of_void(entry: Entry) -> Self {
        Self {
            removal: entry.removal().cloned(),
            void: Some(Box::new(entry)),
            ..Self::default()
        }
    }

    pub(crate) fn came_from(&self) -> Option<TakenFrom> {
        let as_named = || TakenFrom {
            address: self.origin.clone(),
            ..TakenFrom::default()
        };
        (self.kind() == AppKind::Download).then(|| self.taken_from.clone().unwrap_or_else(as_named))
    }

    pub(crate) fn void_app(&self) -> Option<&VoidApp> {
        self.void.as_deref().and_then(Entry::void)
    }

    pub(crate) fn kind(&self) -> AppKind {
        match (&self.void, &self.web) {
            (Some(_), _) => AppKind::Void,
            (None, Some(_)) => AppKind::Web,
            (None, None) => AppKind::Download,
        }
    }

    /// Whether the file installed is `asset`, with the checksum expected.
    /// A record from before SHA-512s were kept has none, so a file checked
    /// against one is never taken for it.
    pub(crate) fn is_file(&self, asset: &str, expected: &Expected) -> bool {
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
pub(crate) struct AppImageRecord {
    pub(crate) file: String,
    #[serde(flatten)]
    pub(crate) version: AppImageVersion,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub(crate) enum AppImageVersion {
    Entry(String),
    Release(String),
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;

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
    fn a_recipe_is_removed_with_its_icons_and_a_link_in_the_place_of_one_stays() {
        let dir = TempDir::new().unwrap();
        let home = Home::at(dir.path());
        let theirs = dir.path().join("theirs");
        fs::write(&theirs, "theirs").unwrap();
        fs::create_dir_all(home.recipes()).unwrap();
        let at = |file: &str| home.recipes().join(file);
        for file in ["notes.toml", "notes.png"] {
            fs::write(at(file), "ours").unwrap();
        }
        for link in ["notes.svg", "linked.toml"] {
            std::os::unix::fs::symlink(&theirs, at(link)).unwrap();
        }
        home.remove_recipe("notes").unwrap();
        assert!(!at("notes.toml").exists() && !at("notes.png").exists());
        assert!(at("notes.svg").is_symlink());
        assert!(home.remove_recipe("linked").unwrap_err().contains("is left as it is"));
        assert!(at("linked.toml").is_symlink());
    }

    #[test]
    fn a_link_that_is_not_the_apps_own_is_left_alone() {
        let dir = TempDir::new().unwrap();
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
        let dir = TempDir::new().unwrap();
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
        let dir = TempDir::new().unwrap();
        let home = Home::at(&dir.path().join("home"));
        let kept = dir.path().join("kept");
        fs::create_dir_all(&kept).unwrap();
        fs::write(kept.join("file"), "x").unwrap();
        fs::create_dir_all(dir.path().join("home/.local/share/tool/versions")).unwrap();
        fs::create_dir_all(dir.path().join("home/.local/bin")).unwrap();
        std::os::unix::fs::symlink(&kept, dir.path().join("home/.local/bin/tool")).unwrap();
        assert!(home.exists(".local/bin/tool").unwrap());
        let mut links = crate::launcher::Links::default();
        assert!(home.remove(".local/bin/tool", &mut links).unwrap());
        assert!(home.remove(".local/share/tool", &mut links).unwrap());
        assert!(!home.remove(".local/share/tool", &mut links).unwrap());
        assert!(!home.exists(".local/share/tool").unwrap());
        assert!(kept.join("file").is_file());
        for outside in ["../kept", "/tmp", "", ".local/../../kept"] {
            assert!(home.remove(outside, &mut links).is_err(), "{outside}");
        }
        assert!(kept.join("file").is_file());
    }

    #[test]
    fn a_record_is_the_file_expected_only_by_the_checksum_of_the_kind_expected() {
        let mut record = crate::journal::tests::record("1");
        let sha256 = Expected::sha256("0".repeat(64), String::new());
        let sha512 = Expected {
            algorithm: Algorithm::Sha512,
            hex: "5".repeat(128),
            source: String::new(),
        };
        assert!(record.is_file("codex-1", &sha256));
        assert!(!record.is_file("codex-2", &sha256));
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
        let dir = TempDir::new().unwrap();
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
        let dir = TempDir::new().unwrap();
        let home = Home::at(dir.path());
        drop(home.lock().unwrap());
        fs::create_dir_all(home.backup("codex")).unwrap();
        fs::write(home.backup("codex").join(INSTALL_RECORD), "{}").unwrap();
        drop(home.lock().unwrap());
        assert!(home.app("codex").join(INSTALL_RECORD).exists());
        assert!(!home.backup("codex").exists());
        fs::create_dir_all(home.backup("codex")).unwrap();
        drop(home.lock().unwrap());
        assert!(!home.backup("codex").exists());
        assert!(home.app("codex").join(INSTALL_RECORD).exists());
        fs::create_dir_all(home.app("new")).unwrap();
        drop(home.lock().unwrap());
        assert!(!home.app("new").exists());
    }

    #[test]
    fn a_symlinked_bin_is_refused_and_what_it_holds_left_alone() {
        let dir = TempDir::new().unwrap();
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
        let dir = TempDir::new().unwrap();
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
        let dir = TempDir::new().unwrap();
        let home = Home::at(dir.path());
        drop(home.lock().unwrap());
        fs::create_dir_all(home.app("codex")).unwrap();
        fs::write(home.app("codex").join(INSTALL_RECORD), "{}").unwrap();
        fs::write(home.backup("codex"), "not a folder").unwrap();
        drop(home.lock().unwrap());
        assert!(home.app("codex").join(INSTALL_RECORD).exists());
        fs::remove_file(home.backup("codex")).unwrap();
        fs::create_dir_all(home.backup("codex").join("sub/inner")).unwrap();
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(home.backup("codex").join("sub"), fs::Permissions::from_mode(0o555)).unwrap();
        let lock = home.lock();
        let _ = fs::set_permissions(home.backup("codex").join("sub"), fs::Permissions::from_mode(0o755));
        assert!(lock.is_ok());
    }
}
