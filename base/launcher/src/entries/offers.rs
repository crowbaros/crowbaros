use super::{Keys, Places};
use crowbar_actions::apps::WEBSITE_ICON;
use crowbar_actions::vendor_apps::catalog::{self, CatalogApp, Machine};
use crowbar_actions::vendor_apps::recipe::check_name;
use crowbar_protocol::launcher::AppOffer;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

pub(super) const BASE_APPS: &str = "/usr/share/crowbaros/base-apps";
const CROWBAROS_APPS: &str = "com.crowbaros.";
const MAX_BASE_APPS_BYTES: u64 = 256 << 10;
const MAX_OFFERS: usize = 64;

#[derive(Default)]
pub(super) struct Installed {
    person: BTreeSet<String>,
    system: BTreeSet<String>,
    local: BTreeSet<String>,
    names: BTreeSet<String>,
}

impl Installed {
    pub(super) fn add_persons(&mut self, id: &str, keys: &Keys<'_>) {
        self.person.insert(id.to_string());
        self.names.extend(keys.name.map(str::to_lowercase));
    }

    pub(super) fn add_systems(&mut self, id: String, keys: &Keys<'_>, is_packaged: bool) {
        if !is_packaged {
            self.local.insert(id.clone());
        }
        self.system.insert(id);
        self.names.extend(keys.name.map(str::to_lowercase));
    }

    fn has(&self, app: &CatalogApp) -> bool {
        let id = format!("{}.desktop", app.found.name);
        app.present
            || self.person.contains(&id)
            || self.system.contains(&id)
            || self.names.contains(&app.found.entry.app.name.to_lowercase())
    }
}

pub(super) fn offers(places: &Places, installed: &Installed) -> Vec<(AppOffer, Option<PathBuf>)> {
    let (apps, _) = catalog::read(&places.recipes, &machine(places));
    apps.into_iter()
        .filter(|app| !app.found.mine && !installed.has(app))
        .take(MAX_OFFERS)
        .map(offer)
        .collect()
}

fn offer(app: CatalogApp) -> (AppOffer, Option<PathBuf>) {
    let file = app.icon_file();
    let name = app.found.name;
    let icon = match &file {
        Some(_) => format!("catalog:{name}"),
        None if app.found.entry.web().is_some() => WEBSITE_ICON.to_string(),
        None => String::new(),
    };
    let about = app.found.entry.app;
    let offer = AppOffer {
        name,
        title: about.name,
        line: app.found.entry.description,
        words: about.words.join(" "),
        icon,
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
        !installed.local.contains(*id)
            && !id.starts_with(CROWBAROS_APPS)
            && base.as_ref().is_some_and(|base| !base.contains(*id))
    };
    let of_the_persons = installed.person.iter().filter(is_an_apps);
    of_the_persons
        .chain(installed.system.iter().filter(was_added))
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
    }
}
