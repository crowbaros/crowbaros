// SPDX-License-Identifier: MIT

use super::{Said, in_words};
use crate::model::failure::said;
use crate::model::item::{AppItem, From, IconRef, ItemId, Mine, Picture, State, Symbol, place};
use crate::model::shelf::{InstalledApp, Reading};
use crowbar_actions::apps::{entry_files, personal_application_dir};
use crowbar_actions::job::NextStep;
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_actions::vendor_apps::recipe::{AppKind, Source, TakenFrom, WebApp};
use crowbar_actions::vendor_apps::{VendorAppList, VendorAppSummary};
use crowbar_vendor_apps::{Catalog, RecipeRevision};

pub(super) fn read() -> Reading {
    let catalog = crowbar_vendor_apps::catalog().unwrap_or_else(|error| Catalog {
        warnings: vec![error.message],
        ..Catalog::default()
    });
    let is_there = |entry: &String| {
        personal_application_dir().is_some_and(|folder| folder.join(entry).is_file())
            || is_of_a_void_app(entry, &catalog) && !entry_files(entry).is_empty()
    };
    of(&catalog, &is_there)
}

fn is_of_a_void_app(entry: &str, catalog: &Catalog) -> bool {
    let of_recipes = catalog.apps.iter().filter_map(|app| app.found.entry.void());
    let others = catalog.with_no_recipe.iter().filter(|app| app.kind == AppKind::Void);
    let mut entries = of_recipes
        .map(|app| &app.entry)
        .chain(others.map(|app| &app.entry))
        .flatten();
    entries.any(|of_it| of_it == entry)
}

fn of(catalog: &Catalog, is_there: &dyn Fn(&String) -> bool) -> Reading {
    let with_no_recipe = catalog.with_no_recipe.iter().map(with_no_recipe);
    let known = catalog
        .apps
        .iter()
        .map(|app| item(app, catalog.taken_from.get(&app.found.name)));
    let mut apps: Vec<AppItem> = known.chain(with_no_recipe).collect();
    for app in &mut apps {
        if catalog.files_missing.iter().any(|name| name == app.id.name()) {
            app.state = State::FilesMissing;
            app.opens = None;
        }
        app.opens = app.opens.take().filter(is_there);
        let brings_its_own = app.mine == Mine::No && app.from != From::Void;
        if let Some(entry) = &app.opens
            && (brings_its_own || app.icon.picture.is_none())
        {
            app.icon.or_else = app.icon.picture.replace(Picture::Entry(entry.clone()));
        }
    }
    apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
    Reading::Catalog {
        apps,
        warnings: catalog.warnings.iter().map(|warning| about_a_recipe(warning)).collect(),
    }
}

pub(super) fn is_a_web_app(entry: &str, catalog: &Reading) -> bool {
    let Reading::Catalog { apps, .. } = catalog else {
        return false;
    };
    apps.iter()
        .any(|app| app.is_web() && app.opens.as_deref() == Some(entry))
}

fn item(known: &CatalogApp, taken_from: Option<&TakenFrom>) -> AppItem {
    let found = &known.found;
    let app = &found.entry.app;
    let its_own = || format!("{}.desktop", found.name);
    let (entry, line, from) = match &found.entry.source {
        Source::Download(recipe) => (
            recipe.has_launcher_entry().then(its_own),
            found.entry.description.clone(),
            match &app.maker {
                Some(maker) if !found.mine => From::Maker(maker.clone()),
                _ => From::Place(taken_from.map_or_else(|| recipe.origin_summary(), |from| place(&from.address))),
            },
        ),
        Source::Void(app) => (app.entry.clone(), found.entry.description.clone(), From::Void),
        Source::Web(web) if found.mine => (Some(its_own()), web.description(), From::address(&web.address)),
        Source::Web(web) => (Some(its_own()), found.entry.description.clone(), From::Web(web.host())),
    };
    let opens = entry.filter(|_| known.present);
    AppItem {
        id: ItemId::App(found.name.clone()),
        name: app.name.clone(),
        line,
        icon: IconRef {
            picture: known.icon_file().map(|path| Picture::File { path, plate: app.plate }),
            ..IconRef::symbol(symbol(&from))
        },
        from,
        group: app.group,
        words: app.words.clone(),
        mine: if found.mine {
            Mine::Own {
                replaces_shipped: found.replaces.is_some(),
            }
        } else {
            Mine::No
        },
        state: if known.present {
            State::Installed
        } else {
            State::NotInstalled
        },
        needed_by: Vec::new(),
        version: None,
        bytes: None,
        opens,
        revision: Some(RecipeRevision::of(&found.toml).to_string()),
        next: found.entry.next.as_ref().map(NextStep::from),
        packages: match &found.entry.source {
            Source::Void(app) => app.packages.clone(),
            Source::Download(_) | Source::Web(_) => Vec::new(),
        },
        needs: match &found.entry.source {
            Source::Download(recipe) => recipe.root.as_ref().map_or_else(Vec::new, |root| root.packages.clone()),
            Source::Void(_) | Source::Web(_) => Vec::new(),
        },
        has_root_change_files: match &found.entry.source {
            Source::Download(recipe) => {
                recipe.system.is_some() || recipe.root.as_ref().is_some_and(|root| !root.install.is_empty())
            }
            Source::Void(_) | Source::Web(_) => false,
        },
        thread: app.thread.clone().filter(|_| found.mine),
    }
}

fn with_no_recipe(app: &VendorAppSummary) -> AppItem {
    let what = if app.recipe_path.is_some() {
        "Its recipe can't be used"
    } else {
        "Its recipe is gone"
    };
    let web = app.address.clone().map(|address| WebApp { address });
    let from = match &app.address {
        Some(address) => From::address(address),
        None if app.kind == AppKind::Void => From::Void,
        None => From::Place(place(app.origin.as_deref().unwrap_or_default())),
    };
    AppItem {
        id: ItemId::App(app.name.clone()),
        name: app.title.clone(),
        line: web.map_or_else(|| what.into(), |web| format!("{} · {what}", web.description())),
        icon: IconRef::symbol(symbol(&from)),
        from,
        group: None,
        words: Vec::new(),
        mine: Mine::No,
        state: State::Installed,
        needed_by: Vec::new(),
        version: None,
        bytes: None,
        opens: app.entry.clone(),
        revision: None,
        next: None,
        packages: app.packages.clone(),
        needs: Vec::new(),
        has_root_change_files: false,
        thread: None,
    }
}

const fn symbol(from: &From) -> Symbol {
    match from {
        From::Web(_) => Symbol::Website,
        From::Maker(_) | From::Place(_) | From::Void => Symbol::App,
    }
}

fn about_a_recipe(warning: &str) -> String {
    let which = warning.split(": ").next().unwrap_or(warning);
    let mut words = said(warning, which);
    if let Some(first) = words.get(..1).map(str::to_uppercase) {
        words.replace_range(..1, &first);
    }
    words
}

pub(super) fn installed() -> Said<Vec<InstalledApp>> {
    let list = crowbar_vendor_apps::list().map_err(|error| in_words(&error, "The installed apps can't be read."))?;
    Ok(measured(list))
}

fn measured(list: VendorAppList) -> Vec<InstalledApp> {
    let installed = list.apps.into_iter().filter(|app| app.installed);
    installed
        .map(|app| InstalledApp {
            bytes: crowbar_vendor_apps::size(&app.name),
            setup_unfinished: app.setup_unfinished,
            name: app.name,
            version: app.version,
        })
        .collect()
}

#[cfg(test)]
mod shipped;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::page::Details;
    use crate::model::remove::question;
    use crate::model::shelf::{Loaded, Shelf};
    use crate::sample;
    use crowbar_actions::vendor_apps::VendorAppKeeps;
    use crowbar_actions::vendor_apps::recipe::{Entry, Found};
    use std::path::PathBuf;

    const RECIPE: &str = r#"
description = "Google's web browser"
format = "appimage"
updates_itself = false

[app]
name = "Google Chrome"

[origin]
github = "example/fast-web"

[assets]
x86_64 = "fast-web.AppImage"

[checksum]
source = "github-digest"

[links]
fast-web = "fast-web.AppImage"
"#;

    fn from(app: &CatalogApp) -> TakenFrom {
        TakenFrom::of(app.found.download().unwrap(), "x86_64", None).unwrap()
    }

    fn known(name: &str, mine: bool, present: bool) -> CatalogApp {
        CatalogApp {
            found: Found {
                name: name.into(),
                path: PathBuf::from("/nowhere").join(format!("{name}.toml")),
                toml: RECIPE.into(),
                entry: Entry::parse(name, RECIPE).unwrap(),
                mine,
                replaces: None,
            },
            present,
        }
    }

    fn apps(reading: Reading) -> Vec<AppItem> {
        let Reading::Catalog { apps, .. } = reading else {
            panic!("the catalog is read");
        };
        apps
    }

    #[test]
    fn an_own_recipe_is_told_from_a_shipped_one_of_the_same_name_wherever_it_is_named() {
        let own = known("fast-web", true, false);
        let catalog = Catalog {
            taken_from: [("fast-web".to_owned(), from(&own))].into(),
            apps: vec![own, known("google-chrome", false, false)],
            ..Catalog::default()
        };
        let [own, shipped] = &apps(of(&catalog, &|_| true))[..] else {
            panic!("there are two");
        };
        assert_eq!((own.name.as_str(), own.tag()), ("Google Chrome", Some("Your recipe")));
        assert_eq!(own.label(), "Google Chrome (fast-web)");
        assert_eq!(own.spoken(), "Google Chrome, Google's web browser, Your recipe");
        assert_eq!((shipped.tag(), shipped.label()), (None, "Google Chrome".into()));
        assert_eq!(own.from, From::Place("github.com/example/fast-web".into()));
    }

    #[test]
    fn only_a_shipped_recipe_is_believed_about_its_maker() {
        let made = |mine| {
            let toml = RECIPE.replace(
                "name = \"Google Chrome\"",
                "name = \"Google Chrome\"\nmaker = \"Google\"",
            );
            let mut app = known("fast-web", mine, true);
            app.found.entry = Entry::parse("fast-web", &toml).unwrap();
            item(&app, Some(&from(&app)))
        };
        let words = |mine| crate::model::installed::line(&made(mine));
        assert_eq!(words(false), "From Google");
        assert_eq!(words(true), "From github.com/example/fast-web");
    }

    #[test]
    fn a_download_is_from_the_whole_of_the_place_that_the_engine_named() {
        let app = known("fast-web", true, false);
        for (address, shown) in [
            ("https://github.com/example/tool", "github.com/example/tool"),
            (
                "https://gitlab.example.org/official/,/somebody/-/raw/main/",
                "gitlab.example.org/official/,/somebody/-/raw/main",
            ),
            ("http://127.0.0.1:8080/repos/a/b", "http://127.0.0.1:8080/repos/a/b"),
        ] {
            let from = TakenFrom {
                address: address.into(),
                ..TakenFrom::default()
            };
            assert_eq!(item(&app, Some(&from)).from, From::Place(shown.into()));
        }
    }

    #[test]
    fn the_thread_of_a_recipe_counts_only_in_one_of_the_person_s_own() {
        let toml = RECIPE.replace("[app]", "[app]\nthread = \"t-0123456789ab\"");
        for mine in [true, false] {
            let mut app = known("fast-web", mine, false);
            app.found.entry = Entry::parse("fast-web", &toml).unwrap();
            assert_eq!(item(&app, None).thread.is_some(), mine);
        }
    }

    #[test]
    fn a_download_names_what_it_adds_to_the_system() {
        let plain = item(&known("fast-web", false, false), None);
        assert_eq!((plain.needs, plain.has_root_change_files), (Vec::new(), false));
        let mut app = known("fast-web", false, false);
        let toml = format!("{RECIPE}\n[root]\npackages = [\"libnotify\"]\n");
        app.found.entry = Entry::parse("fast-web", &toml).unwrap();
        let with_a_package = item(&app, None);
        assert_eq!(with_a_package.needs, ["libnotify"]);
        assert!(!with_a_package.has_root_change_files);
        let toml = format!("{RECIPE}\n[root]\ninstall = [{{ argv = [\"/usr/bin/true\"] }}]\n");
        app.found.entry = Entry::parse("fast-web", &toml).unwrap();
        assert!(item(&app, None).has_root_change_files);
        let toml = include_str!("../../../../libs/crowbar-actions/tests/fixtures/system-files/1password.toml");
        app.found.entry = Entry::parse("1password", toml).unwrap();
        assert!(item(&app, None).has_root_change_files);
    }

    fn website(name: &str, mine: bool, present: bool) -> CatalogApp {
        let toml = "description = \"Notes, docs and team projects\"\n[app]\nname = \"Notion\"\n[web]\naddress = \"https://app.notion.com/x/\"\n";
        let mut app = known(name, mine, present);
        app.found.entry = Entry::parse(name, toml).unwrap();
        app
    }

    #[test]
    fn a_website_says_its_own_address_unless_crowbar_ships_it() {
        let shipped = item(&website("notion", false, false), None);
        assert_eq!(shipped.line, "Notes, docs and team projects");
        assert_eq!(shipped.from, From::Web("app.notion.com".into()));
        assert_eq!(shipped.spoken(), "Notion, Notes, docs and team projects, Web app");
        let own = item(&website("notes", true, false), None);
        assert_eq!(own.from, From::Web("app.notion.com/x/".into()));
        assert_eq!(own.spoken(), "Notion, Website at app.notion.com, Web app");
        assert_eq!(own.label(), "Notion (notes)");
        let mut replacing = website("notion", true, false);
        replacing.found.replaces = Some("/usr/share/notion.toml".into());
        assert_eq!(
            item(&replacing, None).tag(),
            Some("Your recipe, in place of CrowbarOS's")
        );
    }

    #[test]
    fn an_app_whose_recipe_is_for_the_other_kind_is_asked_about_as_what_is_installed() {
        let asked = |kind, address: Option<&str>| {
            let summary = serde_json::json!({
                "name": "localsend", "title": "LocalSend", "description": "", "kind": kind, "needs_root": false,
                "source": "refused", "replaces_shipped": false, "recipe_path": "/nowhere/localsend.toml",
                "origin": "github:example/localsend", "address": address, "installed": true,
            });
            let catalog = Catalog {
                with_no_recipe: vec![serde_json::from_value(summary).unwrap()],
                ..Catalog::default()
            };
            let item = apps(of(&catalog, &|_| true)).remove(0);
            let Some(Details::App(mut app)) = sample::details(&sample::own_recipe().id) else {
                panic!("LocalSend is a download");
            };
            app.keeps = vec![VendorAppKeeps {
                path: ".config/localsend".into(),
                bytes: Some(5_000),
                used_by: Vec::new(),
            }];
            app.removes_packages = vec!["libnotify".into()];
            let asked = question(&item, &Loaded::Ready(Details::App(app)), true, &Shelf::default());
            (item.line, asked)
        };
        let (_, download) = asked("download", None);
        assert_eq!((download.says, download.offer.unwrap().is_ticked), (None, true));
        assert_eq!(download.notes, ["Also removes libnotify."]);
        let (line, website) = asked("web", Some("https://localsend.org/"));
        assert_eq!(line, "Website at localsend.org · Its recipe can't be used");
        assert!(website.says.unwrap().contains("Your browser keeps"));
        assert_eq!((website.offer, website.notes), (None, Vec::new()));
    }

    #[test]
    fn a_void_app_comes_from_void_stands_for_its_packages_and_opens_by_their_entry() {
        let mut app = known("notes", false, true);
        let toml = "description = \"Notes\"\n[void]\npackages = [\"Notes-Desktop\", \"more\"]\nentry = \"org.notes.desktop\"\n";
        app.found.entry = Entry::parse("notes", toml).unwrap();
        let summary = serde_json::json!({
            "name": "tailscale", "title": "Tailscale", "description": "", "kind": "void", "needs_root": true,
            "source": "refused", "recipe_path": "/nowhere/tailscale.toml", "packages": ["tailscale"],
            "entry": "tailscale.desktop", "installed": true,
        });
        let catalog = Catalog {
            apps: vec![app, known("fast-web", false, true)],
            with_no_recipe: vec![serde_json::from_value(summary).unwrap()],
            ..Catalog::default()
        };
        let [_, notes, tailscale] = &apps(of(&catalog, &|_| true))[..] else {
            panic!("there are three");
        };
        assert_eq!(
            (&notes.from, notes.opens.as_deref()),
            (&From::Void, Some("org.notes.desktop"))
        );
        assert_eq!(notes.packages, ["Notes-Desktop", "more"]);
        assert_eq!((&tailscale.from, tailscale.has_no_recipe()), (&From::Void, true));
        assert_eq!(tailscale.packages, ["tailscale"]);
        let of_void = |entry| is_of_a_void_app(entry, &catalog);
        assert!(of_void("org.notes.desktop") && of_void("tailscale.desktop"));
        assert!(!of_void("fast-web.desktop") && !of_void("notes.desktop"));
    }

    #[test]
    fn a_website_has_the_symbol_of_one_until_a_picture_of_its_own_can_be_drawn() {
        let icon = |present, is_there: bool| {
            let catalog = Catalog {
                apps: vec![website("notion", false, present)],
                ..Catalog::default()
            };
            apps(of(&catalog, &|_| is_there)).remove(0).icon
        };
        let picture = Some(Picture::Entry("notion.desktop".into()));
        assert_eq!(icon(false, true), IconRef::symbol(Symbol::Website));
        assert_eq!(icon(true, false), IconRef::symbol(Symbol::Website));
        let its_own = IconRef {
            picture,
            ..IconRef::symbol(Symbol::Website)
        };
        assert_eq!(icon(true, true), its_own);
    }

    #[test]
    fn an_installed_app_has_the_icon_of_its_entry_unless_its_recipe_is_the_person_s_or_it_is_of_void() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("notes.svg");
        std::fs::write(&file, "").unwrap();
        let void = "description = \"Notes\"\n[void]\npackages = [\"notes\"]\nentry = \"notes.desktop\"\n";
        let pictures = |mut app: CatalogApp, is_there: bool| {
            app.found.path = folder.path().join("notes.toml");
            let catalog = Catalog {
                apps: vec![app],
                ..Catalog::default()
            };
            let icon = apps(of(&catalog, &|_| is_there)).remove(0).icon;
            [icon.picture, icon.or_else]
        };
        let of_void = |present| {
            let mut app = known("notes", false, present);
            app.found.entry = Entry::parse("notes", void).unwrap();
            app
        };
        let file = Some(Picture::File {
            path: file.clone(),
            plate: false,
        });
        let its_own = [Some(Picture::Entry("notes.desktop".into())), file.clone()];
        let of_the_catalog = [file, None];
        for kind in [known, website] {
            for mine in [false, true] {
                assert_eq!(pictures(kind("notes", mine, false), true), of_the_catalog);
                assert_eq!(pictures(kind("notes", mine, true), false), of_the_catalog);
            }
            assert_eq!(pictures(kind("notes", false, true), true), its_own);
            assert_eq!(pictures(kind("notes", true, true), true), of_the_catalog);
        }
        for present in [false, true] {
            assert_eq!(pictures(of_void(present), true), of_the_catalog);
        }
    }

    #[test]
    fn a_web_app_is_told_by_its_launcher_entry() {
        let catalog = Catalog {
            apps: vec![known("fast-web", false, true), website("notion", false, true)],
            ..Catalog::default()
        };
        let read = of(&catalog, &|_| true);
        let told = ["notion.desktop", "fast-web.desktop", "other.desktop"].map(|entry| is_a_web_app(entry, &read));
        assert_eq!(told, [true, false, false]);
    }

    #[test]
    fn an_app_opens_by_its_launcher_entry_only_while_that_is_there() {
        let catalog = Catalog {
            apps: vec![known("fast-web", false, true)],
            ..Catalog::default()
        };
        let there = &apps(of(&catalog, &|_| true))[0];
        assert_eq!(there.opens.as_deref(), Some("fast-web.desktop"));
        assert_eq!(
            there.icon,
            IconRef {
                picture: Some(Picture::Entry("fast-web.desktop".into())),
                ..IconRef::symbol(Symbol::App)
            }
        );
        let gone = &apps(of(&catalog, &|_| false))[0];
        assert_eq!((&gone.opens, &gone.icon), (&None, &IconRef::symbol(Symbol::App)));
        assert!(gone.is_installed());
    }

    #[test]
    fn an_app_whose_files_root_has_not_in_place_is_told_from_one_that_is_installed_or_never_was() {
        let summary = serde_json::json!({
            "name": "gone", "title": "Gone", "description": "", "kind": "download", "needs_root": true,
            "source": "missing", "replaces_shipped": false, "origin": "github:example/gone",
            "entry": "gone.desktop", "installed": false, "installed_path": "/home/alex/gone",
        });
        let catalog = Catalog {
            apps: ["never", "fast-web"].map(|name| known(name, false, false)).into(),
            with_no_recipe: vec![serde_json::from_value(summary).unwrap()],
            files_missing: vec!["fast-web".into(), "gone".into()],
            ..Catalog::default()
        };
        let apps = apps(of(&catalog, &|_| true));
        let state = |name: &str| {
            let app = apps.iter().find(|app| app.id.name() == name).unwrap();
            (
                app.state,
                app.opens.as_deref(),
                app.can_be_installed(),
                app.can_be_removed(),
            )
        };
        assert_eq!(state("never"), (State::NotInstalled, None, true, false));
        assert_eq!(state("fast-web"), (State::FilesMissing, None, true, true));
        assert_eq!(state("gone"), (State::FilesMissing, None, false, true));
    }

    #[test]
    fn a_refused_recipe_is_named_and_no_address_is_shown() {
        for (warning, words) in [
            (
                "the recipe /home/alex/x.toml is refused: TOML parse error at line 1\n  |\n1 | x",
                "The recipe /home/alex/x.toml is refused: TOML parse error at line 1",
            ),
            (
                "the recipe /home/alex/x.toml is refused: https://example.org/a is no host",
                "The recipe /home/alex/x.toml is refused",
            ),
        ] {
            assert_eq!(about_a_recipe(warning), words);
        }
    }
}
