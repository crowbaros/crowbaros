use std::path::PathBuf;

use crate::vendor_apps::recipe::{Entry, Source};

/// The folder in the home that holds one folder for each downloaded app.
pub const APPS_FOLDER: &str = ".local/share/crowbaros/apps";
/// The record of an install, in the app's own folder. It is written last, so
/// a folder without one is an install that did not finish.
pub const INSTALL_RECORD: &str = ".crowbar-install.json";

/// Where this machine keeps what says that an app is installed.
#[derive(Clone, Debug)]
pub struct Machine {
    /// The person's home.
    pub home: PathBuf,
}

/// Whether the app is installed, by looking for one file.
pub fn is_present(name: &str, entry: &Entry, machine: &Machine) -> bool {
    match &entry.source {
        Source::Download(_) => machine.home.join(APPS_FOLDER).join(name).join(INSTALL_RECORD).is_file(),
    }
}
