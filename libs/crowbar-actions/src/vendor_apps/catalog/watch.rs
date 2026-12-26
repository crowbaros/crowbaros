use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::PathBuf;

use crowbar_fs::dir_watcher::{ChangeSource, SnapshotWatcher, Target, WatchHandle};

use super::{APPS_FOLDER, INSTALL_RECORD, Machine, SETUP_NOTE};
use crate::error::ActionError;
use crate::vendor_apps::recipe::Places;
use crate::watch::{DirFileWatcher, Stamp, stamp};

/// Follows what [`read`](super::read) reads: the recipes with their icons, and
/// which of the apps are installed, at which release. It also follows the note of
/// what is set up for the Void apps.
pub struct CatalogWatcher {
    recipes: [PathBuf; 2],
    apps: PathBuf,
    followed: Vec<Target>,
    watcher: DirFileWatcher,
    last: BTreeMap<PathBuf, Stamp>,
}

impl SnapshotWatcher for CatalogWatcher {
    type Snapshot = ();

    fn watcher_mut(&mut self) -> &mut impl ChangeSource {
        &mut self.watcher
    }

    fn capture_if_changed(&mut self) -> Option<()> {
        let followed = folders(&self.recipes, &self.apps);
        if followed != self.followed {
            self.watcher.follow(followed.clone());
            self.followed = followed;
        }
        let next = self.stamps();
        (next != std::mem::replace(&mut self.last, next.clone())).then_some(())
    }
}

impl CatalogWatcher {
    /// Begins to follow the recipes in `places` and the apps on `machine`.
    pub fn new(places: &Places, machine: &Machine) -> io::Result<Self> {
        let recipes = [places.person.clone(), places.shipped.clone()];
        let apps = machine.home.join(APPS_FOLDER);
        let followed = folders(&recipes, &apps);
        let mut watch = Self {
            watcher: DirFileWatcher::of(followed.clone())?,
            recipes,
            apps,
            followed,
            last: BTreeMap::new(),
        };
        watch.last = watch.stamps();
        Ok(watch)
    }

    /// Calls `on_change` after each change on a thread of its own, until it
    /// answers false or the handle is dropped.
    pub fn spawn(self, mut on_change: impl FnMut() -> bool + Send + 'static) -> Result<WatchHandle, ActionError> {
        self.watch_in_thread("crowbar-catalog-watch", move |()| on_change())
            .map_err(|error| ActionError::io(format!("Could not follow the catalog: {error}")))
    }

    fn stamps(&self) -> BTreeMap<PathBuf, Stamp> {
        let is_recipe = |file: &PathBuf| {
            let kind = file.extension().and_then(|kind| kind.to_str());
            matches!(kind, Some("toml" | "svg" | "png"))
        };
        let recipes = self.recipes.iter().flat_map(names).filter(is_recipe);
        let records = names(&self.apps).into_iter().map(|app| app.join(INSTALL_RECORD));
        let stamped = |file: PathBuf| stamp(&file).map(|stamp| (file, Some(stamp)));
        let of_apps = records.chain([self.apps.join(SETUP_NOTE)]);
        recipes.chain(of_apps).filter_map(stamped).collect()
    }
}

fn names(folder: &PathBuf) -> Vec<PathBuf> {
    let is_plain = |entry: &fs::DirEntry| !entry.file_name().to_string_lossy().starts_with('.');
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    let mut names: Vec<_> = entries.filter(is_plain).map(|entry| entry.path()).collect();
    names.sort();
    names
}

fn folders(recipes: &[PathBuf; 2], apps: &PathBuf) -> Vec<Target> {
    let whole = |dir: &PathBuf| Target {
        dir: dir.clone(),
        filenames: Vec::new(),
    };
    let record_in = |dir: PathBuf| Target {
        dir,
        filenames: vec![INSTALL_RECORD.into()],
    };
    let installed = names(apps).into_iter().filter(|app| app.is_dir()).map(record_in);
    recipes.iter().chain([apps]).map(whole).chain(installed).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    struct Home(tempfile::TempDir);

    impl Home {
        fn write(&self, file: &str, text: &str) {
            let file = self.0.path().join(file);
            fs::create_dir_all(file.parent().unwrap()).unwrap();
            fs::write(file, text).unwrap();
        }

        fn watcher(&self) -> CatalogWatcher {
            let places = Places {
                person: self.0.path().join("own"),
                shipped: self.0.path().join("shipped"),
            };
            let home = self.0.path().to_owned();
            CatalogWatcher::new(&places, &Machine::of(home)).unwrap()
        }
    }

    fn told(watcher: &mut CatalogWatcher) -> bool {
        watcher.wait_for_change(Duration::from_millis(300)).unwrap().is_some()
    }

    #[test]
    fn a_recipe_an_icon_and_a_finished_install_are_changes_and_work_under_way_is_none() {
        let home = Home(tempfile::tempdir().unwrap());
        home.write("shipped/zed.toml", "one");
        let mut watcher = home.watcher();
        assert!(!told(&mut watcher));
        for (file, text, is_change) in [
            ("own/localsend.toml", "one", true),
            ("own/localsend.toml", "another", true),
            ("own/localsend.png", "drawn", true),
            ("own/notes.txt", "nothing", false),
            (".local/share/crowbaros/apps/.download-zed-1/file", "half", false),
            (".local/share/crowbaros/apps/zed/zed", "unpacked", false),
            (".local/share/crowbaros/apps/zed/.crowbar-install.json", "{}", true),
            (".local/share/crowbaros/apps/zed/log", "running", false),
            (".local/share/crowbaros/apps/.set-up.json", "{\"mesh\":{}}", true),
            (".local/share/crowbaros/apps/.packages.json", "{}", false),
            (
                ".local/share/crowbaros/apps/zed/.crowbar-install.json",
                "{\"a\":1}",
                true,
            ),
        ] {
            home.write(file, text);
            assert_eq!(told(&mut watcher), is_change, "{file}: {text}");
        }
        fs::remove_dir_all(home.0.path().join(".local/share/crowbaros/apps/zed")).unwrap();
        assert!(told(&mut watcher));
    }
}
