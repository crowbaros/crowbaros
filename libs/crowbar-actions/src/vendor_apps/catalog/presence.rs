use std::path::PathBuf;
use std::time::UNIX_EPOCH;

use crate::vendor_apps::recipe::{Entry, Source};

/// The folder in the home that holds one folder for each app it installed.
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

impl Machine {
    /// The record of a downloaded app's install.
    pub fn install_record(&self, name: &str) -> PathBuf {
        self.home.join(APPS_FOLDER).join(name).join(INSTALL_RECORD)
    }

    pub(crate) fn was_changed_between(&self, name: &str, since: u64, now: u64) -> bool {
        let record = self.install_record(name);
        match record.metadata().and_then(|about| about.modified()) {
            Ok(written) => written
                .duration_since(UNIX_EPOCH)
                .is_ok_and(|written| written.as_secs() > since && written.as_secs() <= now),
            Err(_) => record.parent().is_none_or(|folder| !folder.exists()),
        }
    }
}

/// Whether the app is installed, by looking for one file.
pub fn is_present(name: &str, entry: &Entry, machine: &Machine) -> bool {
    match &entry.source {
        Source::Download(_) | Source::Web(_) => machine.install_record(name).is_file(),
    }
}
