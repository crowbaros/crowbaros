// SPDX-License-Identifier: MIT

use super::{Said, in_words};
use crate::model::item::{AppItem, From, IconRef, ItemId, Mine, State, Symbol};
use crate::model::job::said;
use crate::model::shelf::{InstalledApp, Reading};
use crowbar_actions::apps::personal_application_dir;
use crowbar_actions::vendor_apps::catalog::CatalogApp;
use crowbar_actions::vendor_apps::recipe::Source;
use crowbar_actions::vendor_apps::{VendorAppList, VendorAppSummary};
use crowbar_vendor_apps::{Catalog, RecipeRevision};

pub(super) fn read() -> Reading {
    let catalog = crowbar_vendor_apps::catalog().unwrap_or_else(|error| Catalog {
        warnings: vec![error.message],
        ..Catalog::default()
    });
    let is_there = |entry: &String| personal_application_dir().is_some_and(|folder| folder.join(entry).is_file());
    of(&catalog, &is_there)
}

fn of(catalog: &Catalog, is_there: &dyn Fn(&String) -> bool) -> Reading {
    let with_no_recipe = catalog.with_no_recipe.iter().map(with_no_recipe);
    let mut apps: Vec<AppItem> = catalog.apps.iter().map(item).chain(with_no_recipe).collect();
    for app in &mut apps {
        app.opens = app.opens.take().filter(is_there);
        if app.opens.is_none() && matches!(app.icon, IconRef::Entry(_)) {
            app.icon = IconRef::Symbol(Symbol::App);
        }
    }
    apps.sort_by_cached_key(|app| (app.name.to_lowercase(), app.id.clone()));
    Reading::Catalog {
        apps,
        warnings: catalog.warnings.iter().map(|warning| about_a_recipe(warning)).collect(),
    }
}

fn item(known: &CatalogApp) -> AppItem {
    let found = &known.found;
    let app = &found.entry.app;
    let recipe = found.entry.download();
    let entry = recipe.has_launcher_entry().then(|| format!("{}.desktop", found.name));
    let opens = entry.filter(|_| known.present);
    AppItem {
        id: ItemId::App(found.name.clone()),
        name: app.name.clone(),
        line: found.entry.description.clone(),
        from: match &app.maker {
            Some(maker) if !found.mine => From::Maker(maker.clone()),
            _ => From::Place(place(&recipe.origin_summary())),
        },
        group: app.group,
        words: app.words.clone(),
        icon: match (known.icon_file(), &opens) {
            (Some(path), _) => IconRef::File { path, plate: app.plate },
            (None, Some(entry)) => IconRef::Entry(entry.clone()),
            (None, None) => IconRef::Symbol(Symbol::App),
        },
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
        packages: match &found.entry.source {
            Source::Download(_) => Vec::new(),
        },
    }
}

fn with_no_recipe(app: &VendorAppSummary) -> AppItem {
    let is_refused = app.recipe_path.is_some();
    AppItem {
        id: ItemId::App(app.name.clone()),
        name: app.title.clone(),
        line: if is_refused {
            "Its recipe can't be used"
        } else {
            "Its recipe is gone"
        }
        .into(),
        from: From::Place(place(app.origin.as_deref().unwrap_or_default())),
        group: None,
        words: Vec::new(),
        icon: app.entry.clone().map_or(IconRef::Symbol(Symbol::App), IconRef::Entry),
        mine: Mine::No,
        state: State::Installed,
        needed_by: Vec::new(),
        version: None,
        bytes: None,
        opens: app.entry.clone(),
        revision: None,
        packages: Vec::new(),
    }
}

fn place(origin: &str) -> String {
    match origin.strip_prefix("github:") {
        Some(repo) => format!("github.com/{repo}"),
        None => {
            let rest = origin.split_once("://").map_or(origin, |(_, rest)| rest);
            rest.split(['/', ' ']).next().unwrap_or(rest).to_owned()
        }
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
            name: app.name,
            version: app.version,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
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
        let catalog = Catalog {
            apps: vec![known("fast-web", true, false), known("google-chrome", false, false)],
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
            item(&app)
        };
        let words = |mine| crate::model::installed::line(&made(mine));
        assert_eq!(words(false), "From Google");
        assert_eq!(words(true), "From github.com/example/fast-web");
    }

    #[test]
    fn an_app_opens_by_its_launcher_entry_only_while_that_is_there() {
        let catalog = Catalog {
            apps: vec![known("fast-web", false, true)],
            ..Catalog::default()
        };
        let there = &apps(of(&catalog, &|_| true))[0];
        assert_eq!(there.opens.as_deref(), Some("fast-web.desktop"));
        assert_eq!(there.icon, IconRef::Entry("fast-web.desktop".into()));
        let gone = &apps(of(&catalog, &|_| false))[0];
        assert_eq!((&gone.opens, &gone.icon), (&None, &IconRef::Symbol(Symbol::App)));
        assert!(gone.is_installed());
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
