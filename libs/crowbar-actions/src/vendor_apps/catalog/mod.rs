//! The catalog as it is on this machine: every app a recipe describes, and
//! whether it is there. Reading it runs nothing and asks no network.

mod icon;
mod presence;
#[cfg(test)]
mod tests;
pub mod void_apps;
mod watch;

pub use presence::{APPS_FOLDER, INSTALL_RECORD, Machine, SETUP_NOTE, is_present, own_recipes_folder};
pub use watch::CatalogWatcher;

use super::recipe::{Found, Places, shipped_recipes};
use std::path::Path;

/// One app of the catalog on this machine.
pub struct CatalogApp {
    pub found: Found,
    /// Whether the app is installed.
    pub present: bool,
}

impl CatalogApp {
    fn new(found: Found, machine: &Machine) -> Self {
        Self {
            present: is_present(&found.name, &found.entry, machine),
            found,
        }
    }

    /// The ID its maker gives the app's launcher entry, where the recipe names
    /// that entry. CrowbarOS calls the entry of a download after the recipe,
    /// and a package of the same app keeps its maker's.
    pub fn makers_entry_id(&self) -> Option<&str> {
        let entry = &self.found.entry;
        let id = match entry.void() {
            Some(app) => app.entry.as_ref()?,
            None => entry.download()?.desktop.as_ref()?.entry.as_ref()?,
        };
        Path::new(id).file_name()?.to_str()
    }
}

/// Every app the recipes in `places` describe, by name, with a line for each
/// recipe that is refused.
pub fn read(places: &Places, machine: &Machine) -> (Vec<CatalogApp>, Vec<String>) {
    let (found, warnings) = places.list_all();
    let apps = found.into_iter().map(|found| CatalogApp::new(found, machine));
    (apps.collect(), warnings)
}

/// The apps CrowbarOS ships recipes for in the folder `shipped`, by name, but
/// those of the names `is_left_out` answers for. The person's own recipes are
/// not looked at, and a recipe that is refused is passed over.
pub fn read_shipped(shipped: &Path, machine: &Machine, is_left_out: impl Fn(&str) -> bool) -> Vec<CatalogApp> {
    let found = shipped_recipes(shipped, is_left_out).into_iter();
    found.map(|found| CatalogApp::new(found, machine)).collect()
}
