//! The catalog as it is on this machine: every app a recipe describes, and
//! whether it is there. Reading it runs nothing and asks no network.

mod icon;
mod presence;
#[cfg(test)]
mod tests;
pub mod void_apps;
mod watch;

pub use presence::{APPS_FOLDER, INSTALL_RECORD, Machine, is_present};
pub use watch::CatalogWatcher;

use super::recipe::{Found, Places};

/// One app of the catalog on this machine.
pub struct CatalogApp {
    pub found: Found,
    /// Whether the app is installed.
    pub present: bool,
}

/// Every app the recipes in `places` describe, by name, with a line for each
/// recipe that is refused.
pub fn read(places: &Places, machine: &Machine) -> (Vec<CatalogApp>, Vec<String>) {
    let (found, warnings) = places.list_all();
    let apps = found
        .into_iter()
        .map(|found| CatalogApp {
            present: is_present(&found.name, &found.entry, machine),
            found,
        })
        .collect();
    (apps, warnings)
}
