use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crowbar_fs::PERSON_CONFIG_DIR;
use crowbar_ipc::root_helper::SERVICE_DIR;
use serde::Deserialize;

use crate::apps::PERSONAL_APPLICATIONS;
use crate::vendor_apps::recipe::{Entry, Source, check_name};

/// The folder in the home that holds one folder for each app it installed.
pub const APPS_FOLDER: &str = ".local/share/crowbaros/apps";
/// The record of an install, in the app's own folder. It is written last, so
/// a folder without one is an install that did not finish.
pub const INSTALL_RECORD: &str = ".crowbar-install.json";
/// The note beside those folders of what was set up for each Void app. It
/// changes when a setup begins and when it ends.
pub const SETUP_NOTE: &str = ".set-up.json";

const XBPS_DATABASE: &str = "/var/db/xbps";
const PROGRAMS: &str = "/usr/bin";
const MOST_IN_A_RECORD: u64 = 1 << 20;
#[cfg(feature = "test-support")]
const ENV_TEST_SYSTEM: &str = "CROWBAR_TEST_SYSTEM";

/// The folder of the person's own recipes, from the home.
pub fn own_recipes_folder() -> PathBuf {
    Path::new(PERSON_CONFIG_DIR).join("recipes")
}

/// Where this machine keeps what says that an app is installed.
#[derive(Clone, Debug)]
pub struct Machine {
    /// The person's home.
    pub home: PathBuf,
    /// The folder the system is in: `/`.
    pub system: PathBuf,
}

impl Machine {
    /// This machine, for the person whose home it is.
    pub fn of(home: PathBuf) -> Self {
        #[cfg(feature = "test-support")]
        if let Some(system) = std::env::var_os(ENV_TEST_SYSTEM) {
            let system = system.into();
            return Self { home, system };
        }
        let system = "/".into();
        Self { home, system }
    }

    /// The file at `path`, a full path, on this machine's system.
    pub fn at(&self, path: &str) -> PathBuf {
        self.system.join(path.trim_start_matches('/'))
    }

    /// Whether XBPS has this package installed, by the file it keeps of each.
    pub fn has_package(&self, name: &str) -> bool {
        self.package_list(name).is_file()
    }

    /// The list XBPS keeps of an installed package's files, a property list in
    /// XML.
    pub fn package_list(&self, name: &str) -> PathBuf {
        self.at(XBPS_DATABASE).join(format!(".{name}-files.plist"))
    }

    /// Whether this service is on: started with the machine.
    pub fn service_is_on(&self, name: &str) -> bool {
        self.at(SERVICE_DIR).join(name).is_dir()
    }

    /// Where a package's program of this name is.
    pub fn program(&self, name: &str) -> PathBuf {
        self.at(PROGRAMS).join(name)
    }

    /// The record of a downloaded app's install.
    pub fn install_record(&self, name: &str) -> PathBuf {
        self.home.join(APPS_FOLDER).join(name).join(INSTALL_RECORD)
    }

    /// The app whose install put the launcher entry of this ID in the home, as
    /// the record of that install says. The person can have an entry of their
    /// own with the name of an app: that one is no app's.
    pub fn app_of_entry(&self, entry: &str) -> Option<String> {
        #[derive(Deserialize)]
        struct Record {
            #[serde(default)]
            desktop: Vec<PathBuf>,
        }
        let app = entry.strip_suffix(".desktop").filter(|app| check_name(app).is_ok())?;
        let file = Path::new(PERSONAL_APPLICATIONS).join(entry);
        let record = crowbar_fs::read_regular_bounded(&self.install_record(app), MOST_IN_A_RECORD).ok()?;
        let record: Record = serde_json::from_slice(&record).ok()?;
        let is_its_own = record.desktop.contains(&file) && self.home.join(file).is_file();
        is_its_own.then(|| app.to_owned())
    }

    /// The person's own recipe of this name, whether or not there is one.
    pub fn own_recipe(&self, name: &str) -> PathBuf {
        self.home.join(own_recipes_folder()).join(format!("{name}.toml"))
    }

    pub(crate) fn was_changed_between(&self, name: &str, since: u64, now: u64) -> bool {
        self.was_installed_or_removed_between(name, since, now)
            || was_written_between(&self.own_recipe(name), since, now)
    }

    pub(crate) fn was_installed_or_removed_between(&self, name: &str, since: u64, now: u64) -> bool {
        let record = self.install_record(name);
        let is_removed = !record.exists() && record.parent().is_none_or(|folder| !folder.exists());
        is_removed || was_written_between(&record, since, now)
    }
}

fn was_written_between(file: &Path, since: u64, now: u64) -> bool {
    let written = file.metadata().and_then(|about| about.modified()).ok();
    let written = written.and_then(|written| written.duration_since(UNIX_EPOCH).ok());
    written.is_some_and(|written| written.as_secs() > since && written.as_secs() <= now)
}

/// Whether the app is installed, by looking for one file: the record of its
/// install, or the one XBPS keeps of the package that is the app. An app keeps
/// its record when the files root had in place for it are missing, and
/// `crowbar-vendor-apps` tells those apart.
pub fn is_present(name: &str, entry: &Entry, machine: &Machine) -> bool {
    match &entry.source {
        Source::Download(_) | Source::Web(_) => machine.install_record(name).is_file(),
        Source::Void(void) => machine.has_package(void.package()),
    }
}
