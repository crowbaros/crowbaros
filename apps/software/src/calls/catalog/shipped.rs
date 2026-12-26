// SPDX-License-Identifier: MIT

use super::*;
use crate::model::act::Act;
use crate::model::links::{Opening, opening};
use crate::model::page::{Details, remove_button, remove_package_button};
use crate::model::remove::question;
use crate::model::shelf::{InstalledPackages, Loaded, Shelf};
use crate::model::system::{InstalledPackage, Why, rows};
use crate::sample;
use crowbar_actions::vendor_apps::catalog::{Machine, read};
use crowbar_actions::vendor_apps::recipe::{Entry, Places};
use crowbar_actions::vendor_apps::{VendorAppKeeps, VendorAppSetup};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

const NEEDED: [(&str, &[&str]); 7] = [
    ("libreoffice-writer", &["libreoffice-common"]),
    ("libreoffice-calc", &["libreoffice-writer", "libreoffice-common"]),
    ("libreoffice-impress", &["libreoffice-writer", "libreoffice-common"]),
    ("libreoffice-draw", &["libreoffice-impress", "libreoffice-common"]),
    ("libreoffice-math", &["libreoffice-writer", "libreoffice-common"]),
    ("libreoffice-base", &["libreoffice-writer", "libreoffice-common"]),
    ("libreoffice-gnome", &["libreoffice-common"]),
];

fn needs(package: &str) -> Vec<String> {
    let of_it = NEEDED.iter().filter(|(name, _)| *name == package);
    let names = of_it.flat_map(|(_, needs)| *needs);
    names.map(|name| format!("{name}>=1_1")).collect()
}

struct Installed {
    shelf: Shelf,
    recipes: BTreeMap<String, Entry>,
}

fn with_every_void_app_and(others: &[(&str, &str)]) -> Installed {
    let folder = tempfile::tempdir().unwrap();
    let places = Places {
        person: folder.path().join("person"),
        shipped: Path::new(env!("CARGO_MANIFEST_DIR")).join("../../libs/crowbar-actions/recipes"),
    };
    let machine = Machine {
        home: folder.path().join("home"),
        system: folder.path().join("system"),
    };
    let database = machine.system.join("var/db/xbps");
    std::fs::create_dir_all(&database).unwrap();
    let mut packages = Vec::new();
    for app in read(&places, &machine).0 {
        let of_it = app.found.entry.void().map_or(&[][..], |void| &void.packages);
        for name in of_it {
            std::fs::write(database.join(format!(".{name}-files.plist")), "").unwrap();
            packages.push(InstalledPackage {
                name: name.clone(),
                by_hand: true,
                needs: needs(name),
                ..InstalledPackage::default()
            });
        }
    }
    packages.extend(others.iter().map(|(name, need)| InstalledPackage {
        name: (*name).into(),
        by_hand: true,
        needs: vec![format!("{need}>=1_1")],
        ..InstalledPackage::default()
    }));
    let (apps, warnings) = read(&places, &machine);
    assert_eq!(warnings, [""; 0]);
    let of_void = apps.iter().filter(|app| app.found.entry.void().is_some());
    let recipes = of_void.map(|app| (app.found.name.clone(), app.found.entry.clone()));
    let recipes = recipes.collect();
    let catalog = Catalog {
        apps,
        ..Catalog::default()
    };
    let mut shelf = Shelf::default();
    shelf.take(of(&catalog, &|_| true));
    let there = InstalledPackages {
        rows: rows(packages, &BTreeSet::new(), &BTreeMap::new()),
        ..InstalledPackages::default()
    };
    shelf.take(Reading::Packages(Loaded::Ready(there)));
    Installed { shelf, recipes }
}

fn details(name: &str, recipe: &Entry) -> Loaded<Details> {
    let Some(Details::App(mut app)) = sample::details(&ItemId::App("tailscale".into())) else {
        panic!("Tailscale is an app of Void's");
    };
    let void = recipe.void().unwrap();
    let removal = recipe.removal().cloned().unwrap_or_default();
    app.name = name.into();
    app.installed = true;
    let kept = removal.keeps.into_iter().map(|path| VendorAppKeeps {
        path,
        bytes: Some(5_000),
        used_by: Vec::new(),
    });
    app.keeps = kept.collect();
    app.holds = removal.holds;
    app.work = removal.work;
    app.trash_error = None;
    app.trash_waits_for = Vec::new();
    app.removes_packages.clone_from(&void.packages);
    app.removes_packages_error = None;
    app.setup = Some(VendorAppSetup {
        stays: void.stays.clone(),
        ..VendorAppSetup::default()
    });
    Loaded::Ready(Details::App(app))
}

const ENTRIES: [(&str, &str, &str); 10] = [
    ("firefox", "firefox", "firefox"),
    ("libreoffice-base", "libreoffice-base", "libreoffice"),
    ("libreoffice-calc", "libreoffice-calc", "libreoffice"),
    ("libreoffice-draw", "libreoffice-draw", "libreoffice"),
    ("libreoffice-impress", "libreoffice-impress", "libreoffice"),
    ("libreoffice-math", "libreoffice-math", "libreoffice"),
    ("libreoffice-startcenter", "libreoffice-common", "libreoffice"),
    ("libreoffice-writer", "libreoffice-writer", "libreoffice"),
    ("syncthing-start", "syncthing", "syncthing"),
    ("syncthing-ui", "syncthing", "syncthing"),
];

#[test]
fn remove_in_the_applications_grid_asks_about_the_app_whichever_of_its_launcher_entries_it_was() {
    let Installed { shelf, recipes } = with_every_void_app_and(&[]);
    for (entry, package, app) in ENTRIES {
        let entry = format!("{entry}.desktop");
        let link = format!("crowbar-packages://entry/{entry}/remove");
        assert_eq!(opening(Some(&link)), Opening::RemoveOwnerOf(entry.clone()));
        let leads_to = shelf.stand_in(&ItemId::Package(package.into()));
        assert_eq!(leads_to, ItemId::App(app.into()), "{entry}");
        let item = shelf.item(&leads_to).unwrap();
        let asked = question(&item, &details(app, &recipes[app]), true, &shelf);
        assert_eq!(asked.title, format!("Remove {}?", item.name));
        assert_eq!(asked.blocked, None, "{entry}");
        let keeps_something = app != "libreoffice";
        assert_eq!(asked.offer.is_some(), keeps_something, "{entry}: {asked:?}");
        let act = Act::Remove {
            id: leads_to,
            trash: keeps_something,
        };
        assert_eq!(asked.act, act, "{entry}");
    }
}

#[test]
fn each_void_app_can_be_removed_though_its_own_packages_need_each_other() {
    let Installed { shelf, recipes } = with_every_void_app_and(&[]);
    let Loaded::Ready(there) = &shelf.packages else {
        panic!("the packages are read");
    };
    let common = there.iter().find(|row| row.name == "libreoffice-common").unwrap();
    assert_eq!((common.why, common.needed_by.len()), (Why::NeededByOthers, 7));
    assert!(recipes.len() >= 10, "{recipes:?}");
    for (name, recipe) in &recipes {
        let item = shelf.item(&ItemId::App(name.clone())).unwrap();
        assert_eq!(item.needed_by, [""; 0], "{name}");
        assert!(remove_button(&item, &shelf).is_some(), "{name}");
        for details in [Loaded::Loading, details(name, recipe)] {
            let asked = question(&item, &details, false, &shelf);
            assert_eq!(asked.blocked, None, "{name}");
        }
        let first = &recipe.void().unwrap().packages[0];
        let row = there.iter().find(|row| row.name == *first).unwrap();
        let from_its_row = remove_package_button(row, &shelf).map(|button| button.act);
        let from_its_page = remove_button(&item, &shelf).map(|button| button.act);
        if row.why.can_be_removed() {
            assert_eq!(from_its_row, from_its_page, "{name}");
        }
    }
}

#[test]
fn a_package_outside_the_recipe_that_needs_one_of_the_app_s_still_holds_it() {
    let others = [
        ("libreoffice-xtensions", "libreoffice-writer"),
        ("syncthing-gtk", "syncthing"),
    ];
    let Installed { shelf, recipes } = with_every_void_app_and(&others);
    for (app, by) in [("libreoffice", others[0].0), ("syncthing", others[1].0)] {
        let item = shelf.item(&ItemId::App(app.into())).unwrap();
        assert_eq!(item.needed_by, [by], "{app}");
        assert_eq!(remove_button(&item, &shelf), None, "{app}");
        let mut told = details(app, &recipes[app]);
        if let Loaded::Ready(Details::App(app)) = &mut told {
            app.setup.as_mut().unwrap().needed_by = vec![by.into()];
        }
        for details in [Loaded::Loading, told] {
            let asked = question(&item, &details, true, &shelf);
            let why = asked.blocked.unwrap();
            assert!(why.contains(by), "{app}: {why}");
            assert_eq!(asked.offer, None, "{app}");
        }
    }
    let firefox = shelf.item(&ItemId::App("firefox".into())).unwrap();
    assert!(remove_button(&firefox, &shelf).is_some());
}
