use super::icon_cache::Lookup;
use super::{Budget, Keys, Places, icon_length, wire_icon};
use crowbar_actions::apps::WEBSITE_ICON;
use crowbar_actions::vendor_apps::catalog::{self, CatalogApp, Machine};
use crowbar_actions::vendor_apps::recipe::check_name;
use crowbar_fs::{PERSON_CONFIG_DIR, open_dir_beneath_nofollow};
use crowbar_protocol::launcher::{AppOffer, WireIcon};
use rustix::fs::{AtFlags, statat};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

pub(super) const BASE_APPS: &str = "/usr/share/crowbaros/base-apps";
const CROWBAROS_APPS: &str = "com.crowbaros.";
const MAX_BASE_APPS_BYTES: u64 = 256 << 10;
pub(super) const MAX_OFFERS: usize = 64;

#[derive(Default)]
pub(super) struct Installed {
    ids: BTreeSet<String>,
    names: BTreeSet<String>,
    persons: BTreeSet<String>,
    packaged: BTreeSet<String>,
    masked: BTreeSet<String>,
}

impl Installed {
    fn add(&mut self, id: &str, keys: &Keys<'_>) {
        self.ids.insert(id.to_string());
        self.names.extend(keys.name.map(str::to_lowercase));
    }

    pub(super) fn add_persons(&mut self, id: &str, keys: &Keys<'_>) {
        self.add(id, keys);
        if !keys.no_display {
            self.persons.insert(id.to_string());
        }
    }

    pub(super) fn add_systems(&mut self, id: String, keys: &Keys<'_>, is_packaged: bool) {
        self.add(&id, keys);
        if !is_packaged {
            self.masked.insert(id);
        } else if !keys.no_display {
            self.packaged.insert(id);
        }
    }

    pub(super) fn mask(&mut self, id: &str) {
        self.masked.insert(id.to_string());
    }

    fn has(&self, app: &CatalogApp) -> bool {
        app.present
            || self.ids.contains(&format!("{}.desktop", app.found.name))
            || app.makers_entry_id().is_some_and(|id| self.ids.contains(id))
            || self.names.contains(&app.found.entry.app.name.to_lowercase())
    }
}

pub(super) fn offers(places: &Places, installed: &Installed) -> Vec<(AppOffer, Option<PathBuf>)> {
    let folder = Path::new(PERSON_CONFIG_DIR).join("recipes");
    let own = open_dir_beneath_nofollow(&places.home, &folder).ok();
    let has_own = |name: &str| {
        let is_there = |own| statat(own, format!("{name}.toml"), AtFlags::SYMLINK_NOFOLLOW).is_ok();
        own.as_ref().is_some_and(is_there)
    };
    let machine = machine(places);
    let is_in_the_home = |app: &CatalogApp| machine.install_record(&app.found.name).is_file();
    catalog::read_shipped(&places.recipes, &machine, has_own)
        .into_iter()
        .filter(|app| !installed.has(app) && !is_in_the_home(app))
        .take(MAX_OFFERS)
        .map(offer)
        .collect()
}

pub(super) fn draw(
    offer: &mut AppOffer,
    file: &Path,
    lookup: &mut Lookup<'_>,
    budget: &mut Budget,
    icons: &mut BTreeMap<String, WireIcon>,
) {
    let name = format!("catalog:{}", offer.name);
    let Some(icon) = lookup.file(file).map(|rgba| wire_icon(&rgba)) else {
        return;
    };
    if budget.takes(icon_length(&name, &icon) + name.len()) {
        icons.insert(name.clone(), icon);
        offer.icon = name;
    }
}

fn offer(app: CatalogApp) -> (AppOffer, Option<PathBuf>) {
    let file = app.icon_file();
    let symbol = app.found.entry.web().map_or("", |_| WEBSITE_ICON);
    let about = app.found.entry.app;
    let offer = AppOffer {
        name: app.found.name,
        title: about.name,
        line: app.found.entry.description,
        words: about.words.join(" "),
        icon: symbol.to_string(),
        plate: about.plate,
    };
    (offer, file)
}

pub(super) fn removable(places: &Places, installed: &Installed) -> BTreeSet<String> {
    let machine = machine(places);
    let is_an_apps = |id: &&String| {
        id.strip_suffix(".desktop")
            .is_some_and(|name| check_name(name).is_ok() && machine.install_record(name).is_file())
    };
    let base = base_apps(&places.base_apps);
    let was_added = |id: &&String| {
        !installed.masked.contains(*id)
            && !id.starts_with(CROWBAROS_APPS)
            && base.as_ref().is_some_and(|base| !base.contains(*id))
    };
    let of_the_persons = installed.persons.iter().filter(is_an_apps);
    of_the_persons
        .chain(installed.packaged.iter().filter(was_added))
        .cloned()
        .collect()
}

fn base_apps(file: &Path) -> Option<BTreeSet<String>> {
    let text = crowbar_fs::read_regular_bounded(file, MAX_BASE_APPS_BYTES).ok()?;
    let ids = String::from_utf8(text).ok()?;
    Some(ids.lines().map(str::to_string).collect())
}

fn machine(places: &Places) -> Machine {
    Machine {
        home: places.home.clone(),
        system: places.system.clone(),
    }
}
