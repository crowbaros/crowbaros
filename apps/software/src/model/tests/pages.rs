// SPDX-License-Identifier: MIT

use super::{SMALL, app, details, labels, package, shelf, shelf_of, to_install, told};
use crate::calls::Machine;
use crate::model::act::{Act, Route};
use crate::model::installed;
use crate::model::item::{AppItem, From, ItemId, Mine, Picture, State};
use crate::model::job::{Ended, How, JobView};
use crate::model::page::{
    AppPage, Button, Details, Fact, Head, Look, Missing, PackageDetails, RowEnd, open_button, page, row_end,
};
use crate::model::remove::question;
use crate::model::request;
use crate::model::shelf::{Loaded, Part, Reading, Shelf};
use crate::model::system::Why;
use crate::sample::{self, scripted::Scripted};
use crowbar_actions::job::JobRequest;
use crowbar_actions::vendor_apps::recipe::{AptPackage, TakenFrom};
use crowbar_actions::vendor_apps::{HeldBy, VendorAppDetails, VendorAppSystem};
use proptest::prelude::*;
use std::path::Path;

fn facts(page: &AppPage) -> Vec<(&str, &str, &str)> {
    page.facts
        .iter()
        .map(|fact| {
            let small = fact.small.as_deref().or(fact.names.as_deref());
            (fact.label, fact.value.as_str(), small.unwrap_or_default())
        })
        .collect()
}

fn page_of(shelf: &Shelf, id: &ItemId) -> AppPage {
    page(&shelf.item(id).unwrap(), &details(id), shelf)
}

fn with_own_recipe(replaces_shipped: bool) -> Shelf {
    let mut shelf = shelf();
    shelf.catalog.push(AppItem {
        mine: Mine::Own { replaces_shipped },
        ..sample::own_recipe()
    });
    shelf
}

#[test]
fn the_page_of_an_app_says_what_the_picture_says() {
    let page = page_of(&shelf(), &app("spotify"));
    assert_eq!(labels(&page.head), ["Install"]);
    assert_eq!((page.panels.as_slice(), page.missing.as_ref()), (&[][..], None));
    assert_eq!(
        facts(&page),
        [
            (
                "From",
                "Spotify",
                "repository.spotify.com. The download must match the checksum Spotify publishes."
            ),
            ("Version", "1.3.4.258", ""),
            ("Download", "179 MB", ""),
            (
                "Also adds",
                "2 small Void packages",
                "libayatana-appindicator, libayatana-indicator"
            ),
            ("Needs", "Your yes once, to add the 2 Void packages", ""),
        ]
    );
}

#[test]
fn the_page_of_an_own_recipe_says_where_it_comes_from_and_shows_its_text() {
    let id = app("localsend");
    let page = page_of(&with_own_recipe(false), &id);
    assert_eq!(labels(&page.head), ["Install", "Discard recipe"]);
    let [panel] = &page.panels[..] else {
        panic!("one panel: {:?}", page.panels);
    };
    assert_eq!(panel.title, "A recipe in your own folder");
    assert_eq!(
        panel.words,
        "CrowbarOS hasn't tested it. Check that this is where you expect it to come from. The recipe is localsend.toml."
    );
    assert!(page.recipe.as_ref().unwrap().contains("localsend/localsend"));
    assert_eq!(
        facts(&page),
        [
            (
                "From",
                "github.com/localsend/localsend",
                "Releases of this repository on GitHub."
            ),
            (
                "Checked by",
                "GitHub's checksum for the file",
                "Looked up just now, and it is there."
            ),
            (
                "Needs",
                "Nothing. It installs in your home folder",
                "A recipe of your own can never install the maker's files as root."
            ),
            ("Updates", "With everything else", ""),
        ]
    );
    let mut shelf = with_own_recipe(false);
    for how in [How::Failed, How::CalledOff] {
        shelf.take(Reading::Job {
            app: Some(JobView {
                item: id.clone(),
                ended: Some(Ended {
                    how,
                    why: Some("Why.".into()),
                    notes: Vec::new(),
                    printed: None,
                }),
                ..sample::installing()
            }),
            updating: None,
        });
        let titles: Vec<String> = page_of(&shelf, &id)
            .panels
            .into_iter()
            .map(|panel| panel.title)
            .collect();
        assert_eq!(titles, ["Spotify wasn't installed", "A recipe in your own folder"]);
    }
    let replacing = page_of(&with_own_recipe(true), &id).panels.remove(0);
    assert!(replacing.words.ends_with("It replaces CrowbarOS's own for LocalSend."));
}

#[test]
fn each_fact_is_there_only_while_it_is_true() {
    let shelf = shelf();
    let id = app("slack");
    let item = shelf.item(&id).unwrap();
    let shown = |item: &AppItem, change: fn(&mut VendorAppDetails), label: &str| {
        let page = page(item, &told(&id, change), &shelf);
        let of_it = |fact: &Fact| (fact.label == label).then(|| fact.value.clone());
        page.facts.iter().find_map(of_it)
    };
    let new = |change, label| shown(&item, change, label);
    assert_eq!(new(|_| {}, "Also adds"), None);
    let one = |app: &mut VendorAppDetails| app.missing_packages = vec!["nss".into()];
    assert_eq!(new(one, "Also adds").as_deref(), Some("1 Void package"));
    assert_eq!(
        new(one, "Needs").as_deref(),
        Some("Your yes once, to add the Void package")
    );
    let large = |app: &mut VendorAppDetails| {
        app.missing_packages = vec!["qt6".into(), "nss".into()];
        app.missing_packages_bytes = Some(5_000_000);
    };
    assert_eq!(new(large, "Also adds").as_deref(), Some("2 Void packages"));
    assert_eq!(
        new(|_| {}, "Needs").as_deref(),
        Some("Nothing. It installs in your home folder")
    );
    assert_eq!(new(|_| {}, "Updates"), None);
    assert_eq!(
        new(|app| app.updates_itself = Some(true), "Updates").as_deref(),
        Some("It updates itself")
    );
    let noted = |app: &mut VendorAppDetails| app.notes = vec!["One.".into(), "Two.".into()];
    assert_eq!(new(noted, "Good to know").as_deref(), Some("One. Two."));

    let there = AppItem {
        state: State::Installed,
        bytes: Some(300_000_000),
        version: Some("4.1".into()),
        ..item.clone()
    };
    let installed = |label| {
        let change = |app: &mut VendorAppDetails| {
            app.installed = true;
            app.links = [("slack".into(), "bin/slack".into())].into();
            app.missing_packages = vec!["nss".into()];
        };
        shown(&there, change, label)
    };
    assert_eq!(installed("Version").as_deref(), Some("4.1"));
    assert_eq!(installed("Installed size").as_deref(), Some("300 MB"));
    let empty = AppItem {
        bytes: Some(0),
        ..there.clone()
    };
    assert_eq!(shown(&empty, |app| app.installed = true, "Installed size"), None);
    assert_eq!(installed("Start").as_deref(), Some("Type slack in a terminal"));
    for gone in ["Needs", "Download", "Also adds", "Checked by"] {
        assert_eq!(installed(gone), None, "{gone}");
    }
}

#[test]
fn an_app_on_github_is_checked_by_what_is_published_there() {
    let shelf = shelf();
    let id = app("ghostty");
    let from_github = told(&id, |app| app.origin = Some("github:example/ghostty".into()));
    let page = page(&shelf.item(&id).unwrap(), &from_github, &shelf);
    assert_eq!(
        facts(&page)[0],
        (
            "From",
            "pkgforge",
            "github.com/example/ghostty. The download must match the checksum published there."
        )
    );
}

#[test]
fn an_update_that_is_ready_is_the_primary_act_of_an_app_and_waits_for_the_rest_of_void() {
    let shelf = shelf();
    let chrome = page_of(&shelf, &app("google-chrome"));
    assert_eq!(labels(&chrome.head), ["Update", "Open", "Remove…"]);
    let version = chrome.facts.iter().find(|fact| fact.label == "Version").unwrap();
    assert_eq!(version.value, "158.0.8104.71");
    assert_eq!(
        version.small.as_deref(),
        Some("159.0.8154.112 is ready. It is running now. Reopen it afterwards.")
    );

    let mut krita = shelf.item(&package("krita")).unwrap();
    assert_eq!(krita.state, State::Installed);
    krita.state = State::UpdateReady;
    let krita = page(&krita, &details(&package("krita")), &shelf);
    assert_eq!(labels(&krita.head), ["Open", "Remove…"]);
    let panel = &krita.panels[0];
    assert_eq!(panel.title, "An update is ready");
    assert_eq!(panel.button.as_ref().unwrap().act, Act::Go(Route::Updates));
}

#[test]
fn a_package_names_the_version_that_the_look_for_updates_found() {
    let shelf = shelf();
    let id = package("mesa");
    let Loaded::Ready(Details::Package(mut mesa)) = details(&id) else {
        panic!("mesa is a package");
    };
    mesa.package.version = "26.2.8_1".into();
    mesa.package.installed_version = Some("26.2.8_1".into());
    let version = |shelf: &Shelf| {
        let item = shelf.item(&id).unwrap();
        let page = page(&item, &Loaded::Ready(Details::Package(mesa.clone())), shelf);
        let version = page.facts.into_iter().find(|fact| fact.label == "Version").unwrap();
        (version.value, version.small)
    };
    let newer = Some("26.2.8_2 is ready.".to_owned());
    assert_eq!(version(&shelf), ("26.2.8_1".into(), newer));
    let mut up_to_date = shelf.clone();
    up_to_date.take(Reading::Updates(Default::default()));
    assert_eq!(version(&up_to_date), ("26.2.8_1".into(), None));
}

#[test]
fn an_app_is_said_to_run_only_while_it_does_and_an_update_would_replace_it() {
    let shelf = shelf();
    let small = |shelf: &Shelf, runs: bool| {
        let id = app("google-chrome");
        let details = told(&id, |app| {
            if !runs {
                app.running.clear();
            }
        });
        let page = page(&shelf.item(&id).unwrap(), &details, shelf);
        let version = page.facts.into_iter().find(|fact| fact.label == "Version");
        version.unwrap().small
    };
    assert_eq!(small(&shelf, false).as_deref(), Some("159.0.8154.112 is ready."));
    let mut no_release = shelf.clone();
    for ready in &mut no_release.updates.apps {
        ready.release = None;
    }
    assert_eq!(small(&no_release, false), None);
    assert_eq!(
        small(&no_release, true).as_deref(),
        Some("It is running now. Reopen it afterwards.")
    );
    let mut up_to_date = shelf;
    up_to_date.take(Reading::Updates(Default::default()));
    assert_eq!(small(&up_to_date, true), None);
}

#[test]
fn a_package_says_whether_it_can_go_and_who_needs_it() {
    let mut shelf = shelf();
    for (name, buttons, stays) in [
        ("mesa", &[][..], Some("mpv needs it")),
        ("git", &[], Some("Part of CrowbarOS")),
        ("krita", &["Open", "Remove…"], None),
        ("notion", &["Install"], None),
    ] {
        let page = page_of(&shelf, &package(name));
        assert_eq!(page.is_technical, name != "krita");
        assert_eq!(labels(&page.head), buttons, "{name}");
        let fact = page.facts.iter().find(|fact| fact.label == "Stays");
        assert_eq!(fact.map(|fact| fact.value.as_str()), stays, "{name}");
        assert_eq!(page.about.is_empty(), stays.is_some(), "{name}: {:?}", page.about);
    }
    assert_eq!(
        facts(&page_of(&shelf, &package("notion"))),
        [
            (
                "From",
                "Void Linux",
                "Signed by Void, the system CrowbarOS is built on."
            ),
            ("Version", "4.0.4_1", ""),
            ("Download", "4.0 MB", ""),
            ("Installed size", "13 MB", ""),
            ("Licence", "GPL-3.0-or-later", ""),
            ("Needs", "Your yes once, to install a system package", ""),
        ]
    );
    let size_of = |bytes, told: &str| {
        let Loaded::Ready(Details::Package(mut read)) = details(&package("krita")) else {
            panic!("krita is a package");
        };
        read.package.installed_size = Some(told.into());
        let mut item = shelf.item(&package("krita")).unwrap();
        item.bytes = bytes;
        let page = page(&item, &Loaded::Ready(Details::Package(read)), &shelf);
        let size = page.facts.into_iter().find(|fact| fact.label == "Installed size");
        size.map(|size| size.value)
    };
    assert_eq!(size_of(None, "12MB").as_deref(), Some("13 MB"));
    assert_eq!([size_of(Some(0), "0B"), size_of(None, "0B")], [None, None]);
    let mut there = sample::packages();
    let mesa = there.rows.iter_mut().find(|row| row.name == "mesa").unwrap();
    for (needed_by, words) in [
        (&["a", "b"][..], "a and b need it"),
        (&["a", "b", "c"], "a, b and c need it"),
        (&["a", "b", "c", "d"], "a, b, c and 1 other need it"),
        (&["a", "b", "c", "d", "e"], "a, b, c and 2 others need it"),
    ] {
        mesa.needed_by = needed_by.iter().map(|name| (*name).into()).collect();
        let rows = vec![mesa.clone()];
        shelf.take(Reading::Packages(Loaded::Ready(
            crate::model::shelf::InstalledPackages {
                rows,
                ..Default::default()
            },
        )));
        let page = page_of(&shelf, &package("mesa"));
        assert_eq!(page.facts.last().unwrap().value, words);
    }
}

#[test]
fn a_package_with_an_app_has_both_names_and_what_void_says_it_is() {
    let icons = tempfile::tempdir().unwrap();
    for icon in ["nvidia.png", "calibre--calibre-gui.png", "puzzles.png"] {
        std::fs::write(icons.path().join(icon), "").unwrap();
    }
    let shelf = shelf_of(&Scripted::new(icons.path()));
    for (name, shown, beside, line, title, others) in [
        (
            "nvidia",
            "NVIDIA X Server Settings",
            Some("nvidia"),
            "NVIDIA drivers for linux",
            None,
            0,
        ),
        (
            "calibre",
            "Calibre",
            Some("calibre"),
            "Ebook management application",
            Some("Also in it"),
            3,
        ),
        (
            "puzzles",
            "puzzles",
            None,
            "Simon Tatham's Portable Puzzle Collection",
            Some("Apps in it"),
            12,
        ),
    ] {
        let id = package(name);
        let item = shelf.item(&id).unwrap();
        let before = page(&item, &Loaded::Loading, &shelf);
        let told = sample::details_from(&id, icons.path()).unwrap();
        let after = page(&item, &Loaded::Ready(told), &shelf);
        for page in [&before, &after] {
            assert_eq!((page.name.as_str(), page.package.as_deref()), (shown, beside));
            assert_eq!((page.line.as_str(), page.is_technical), (line, beside.is_none()));
            assert_eq!(page.icon.picture.is_some(), beside.is_some(), "{name}");
        }
        assert_eq!(before.within, None);
        let within = after.within;
        assert_eq!(within.as_ref().map(|within| within.title), title);
        assert_eq!(within.map_or(0, |within| within.apps.len()), others);
    }
    let puzzles = sample::details_from(&package("puzzles"), icons.path()).unwrap();
    let item = shelf.item(&package("puzzles")).unwrap();
    let within = page(&item, &Loaded::Ready(puzzles), &shelf).within.unwrap();
    let black_box = within.apps.into_iter().find(|app| app.name == "Black Box").unwrap();
    assert_eq!(black_box.line, "Ball-finding puzzle");
    let icon = Picture::File {
        path: icons.path().join("puzzles.png"),
        plate: false,
    };
    assert_eq!(black_box.icon.picture, Some(icon));
}

#[test]
fn each_app_in_an_installed_package_can_be_opened_until_its_removal_begins() {
    let machine = Scripted::new(Path::new(""));
    let id = package("puzzles");
    let opens = |shelf: &Shelf, details: &Loaded<Details>| -> Vec<Button> {
        let page = page(&shelf.item(&id).unwrap(), details, shelf);
        page.within.unwrap().apps.iter().filter_map(open_button).collect()
    };
    let mut shelf = shelf_of(&machine);
    assert_eq!(opens(&shelf, &machine.show(&id, false).into()), []);

    let added = sample::packages_with(&["puzzles"], Path::new(""));
    machine.set(Part::Packages, Reading::Packages(Loaded::Ready(added)));
    let told: Loaded<Details> = machine.show(&id, false).into();
    assert_eq!(opens(&shelf, &told), [], "it is not known to be there");
    shelf.take(machine.read(Part::Packages));
    let buttons = opens(&shelf, &told);
    assert_eq!(buttons.len(), 12);
    assert_eq!(
        (buttons[0].name.as_str(), &buttons[0].act, buttons[0].look),
        (
            "Open Bridges",
            &Act::Open("puzzles-bridges.desktop".into()),
            Look::Quiet
        )
    );
    let Loaded::Ready(Details::Package(mut one)) = told.clone() else {
        panic!("it is a package");
    };
    one.opens = vec!["puzzles-cube.desktop".into()];
    let one = opens(&shelf, &Loaded::Ready(Details::Package(one)));
    assert_eq!(one.iter().map(|open| &*open.name).collect::<Vec<_>>(), ["Open Cube"]);

    shelf.asked = Some(JobView::of_a_removal(&shelf.item(&id).unwrap()));
    assert_eq!(opens(&shelf, &told), []);
}

#[test]
fn the_app_of_a_package_is_opened_whatever_brought_the_package() {
    let calibre = |why, needed_by: &[&str]| {
        let mut there = sample::packages_with(&["calibre"], Path::new(""));
        there.apps.clear();
        let row = there.rows.iter_mut().find(|row| row.name == "calibre").unwrap();
        (row.why, row.needed_by) = (why, needed_by.iter().map(|name| (*name).into()).collect());
        there
    };
    for (name, there, buttons, entry) in [
        ("chromium", sample::packages(), &["Open"][..], "chromium.desktop"),
        ("nvidia", sample::packages(), &["Open"], "nvidia-settings.desktop"),
        (
            "calibre",
            calibre(Why::NeededByOthers, &["mpv"]),
            &["Open"],
            "calibre-gui.desktop",
        ),
        (
            "calibre",
            calibre(Why::NotNeeded, &[]),
            &["Open", "Remove…"],
            "calibre-gui.desktop",
        ),
    ] {
        let machine = Scripted::new(Path::new(""));
        machine.set(Part::Packages, Reading::Packages(Loaded::Ready(there)));
        let mut shelf = shelf_of(&machine);
        let id = package(name);
        let item = shelf.item(&id).unwrap();
        assert_eq!(item.opens, None);
        let could_be_opened = AppItem {
            opens: Some(entry.into()),
            ..item.clone()
        };
        let Ok(Details::Package(told)) = machine.show(&id, false) else {
            panic!("{name} is a package");
        };
        let page_of = |item: &AppItem, told: &PackageDetails, shelf: &Shelf| {
            page(item, &Loaded::Ready(Details::Package(Box::new(told.clone()))), shelf)
        };
        let shown = |told: &PackageDetails, shelf: &Shelf| page_of(&item, told, shelf);
        let page = shown(&told, &shelf);
        assert_eq!(labels(&page.head), buttons, "{name}");
        let Head::Buttons(drawn) = &page.head else {
            panic!("no job runs");
        };
        assert_eq!(drawn[0].act, Act::Open(entry.into()));
        assert_eq!(
            (drawn[0].name.as_str(), drawn[0].look),
            (&*format!("Open {}", item.name), Look::Primary)
        );
        let below = page.within.into_iter().flat_map(|within| within.apps);
        assert!(!below.into_iter().any(|app| app.opens.as_deref() == Some(entry)));

        let mut hidden = told.clone();
        hidden.opens.retain(|open| open != entry);
        assert_eq!(labels(&shown(&hidden, &shelf).head), &buttons[1..], "{name}");
        let page = page_of(&could_be_opened, &hidden, &shelf);
        assert_eq!(
            labels(&page.head),
            &buttons[1..],
            "{name}, hidden since the list was read"
        );
        shelf.asked = Some(JobView::of_a_removal(&item));
        assert_eq!(labels(&shown(&told, &shelf).head), ["job"]);
    }
}

#[test]
fn an_installed_app_without_a_recipe_says_so_and_can_still_be_opened_and_removed() {
    let mut shelf = shelf();
    let id = app("localsend");
    shelf.catalog.push(AppItem {
        line: "Its recipe can't be used".into(),
        mine: Mine::No,
        state: State::Installed,
        revision: None,
        opens: Some("localsend.desktop".into()),
        ..sample::own_recipe()
    });
    let mut ready = shelf.updates.clone();
    ready.apps[0].name = "localsend".into();
    shelf.take(Reading::Updates(ready));
    let why = "The recipe localsend.toml is refused: `format` is missing.";
    let refused = told(&id, |app| {
        app.installed = true;
        app.recipe_error = Some(why.into());
        app.latest = None;
        app.latest_error = Some("It has no recipe that can be used.".into());
    });
    let item = shelf.item(&id).unwrap();
    assert_eq!(item.label(), "LocalSend");
    let page = page(&item, &refused, &shelf);
    assert_eq!(labels(&page.head), ["Open", "Remove…"]);
    let panel = &page.panels[0];
    assert_eq!(panel.title, "Its recipe can't be used");
    assert!(panel.words.starts_with(why), "{}", panel.words);
    assert_eq!((page.missing, page.recipe), (None, None));
}

fn files_of_root_s() -> VendorAppSystem {
    VendorAppSystem {
        folder: Some("/opt/Slack".into()),
        release: None,
        files: None,
        programs: Vec::new(),
        groups: Vec::new(),
        in_place: None,
        changing: false,
        error: None,
    }
}

#[test]
fn an_app_with_files_of_root_s_says_who_lists_them_and_when_an_update_comes() {
    let mut shelf = shelf();
    let id = app("slack");
    for installed in [false, true] {
        let entry = shelf.catalog.iter_mut().find(|app| app.id == id).unwrap();
        entry.state = if installed {
            State::Installed
        } else {
            State::NotInstalled
        };
        let item = shelf.item(&id).unwrap();
        let details = told(&id, |app| {
            app.installed = installed;
            app.system = Some(files_of_root_s());
        });
        let page = page(&item, &details, &shelf);
        let shown = facts(&page);
        let of = |label: &str| shown.iter().find(|(found, ..)| *found == label);
        let from = "downloads.example.org. The download must match the checksum CrowbarOS lists.";
        assert_eq!(of("From").unwrap().2, from);
        assert_eq!(of("Updates").unwrap().1, "When CrowbarOS lists a new release");
        assert_eq!(of("Needs").is_some(), !installed);
    }
}

#[test]
fn an_app_whose_files_are_missing_can_be_removed_and_installed_again_where_it_has_a_recipe() {
    let why = "the recipe slack.toml is refused: `format` is missing";
    let gone = "/opt/Slack is gone, as after a snapshot is restored.";
    for (revision, refused, buttons, next) in [
        (
            Some("1"),
            None,
            &["Install", "Remove…"][..],
            "Install the app again, or remove it.",
        ),
        (
            None,
            None,
            &["Remove…"],
            "Its recipe is gone, so you can only remove the app.",
        ),
        (
            None,
            Some(why),
            &["Remove…"],
            "You can only remove the app: the recipe slack.toml is refused: `format` is missing",
        ),
    ] {
        let mut shelf = shelf();
        let id = app("slack");
        let slack = shelf.catalog.iter_mut().find(|app| app.id == id).unwrap();
        slack.state = State::FilesMissing;
        slack.revision = revision.map(Into::into);
        if revision.is_none() {
            slack.line = "Its recipe is gone".into();
        }
        let mut ready = shelf.updates.clone();
        ready.apps[0].name = "slack".into();
        shelf.take(Reading::Updates(ready));
        let item = shelf.item(&id).unwrap();
        assert_eq!(item.state, State::FilesMissing);
        assert!(installed::apps(&shelf).contains(&&item));
        assert_eq!(installed::line(&item), "Its files are missing");
        assert!(item.spoken().ends_with(", Its files are missing"), "{}", item.spoken());

        let details = told(&id, |app| {
            app.recipe_error = refused.map(Into::into);
            app.system = Some(files_of_root_s());
            if revision.is_none() {
                app.latest = None;
                app.latest_error = Some("It has no recipe that can be used.".into());
            }
        });
        let page = page(&item, &details, &shelf);
        assert_eq!(labels(&page.head), buttons);
        let [panel] = &page.panels[..] else {
            panic!("one panel: {:?}", page.panels);
        };
        assert_eq!(panel.title, "Its files are missing");
        assert_eq!(panel.words, format!("{gone} {next}"));
        assert_eq!(page.missing, None);
        let needs = page.facts.iter().find(|fact| fact.label == "Needs");
        let needs = needs.map(|fact| fact.value.as_str());
        let as_root = "Your yes once, to add files that only root can change";
        assert_eq!(needs, revision.map(|_| as_root));
        let updates = page.facts.iter().any(|fact| fact.label == "Updates");
        assert_eq!(updates, revision.is_some(), "nothing updates an app without a recipe");

        let end = row_end(&item, &shelf);
        assert_eq!(matches!(end, RowEnd::Button(_)), revision.is_some(), "{end:?}");
        let asked = question(&item, &details, false, &shelf);
        assert_eq!(asked.blocked, None);
    }
}

#[test]
fn an_own_recipe_for_an_app_whose_files_are_missing_is_looked_over_before_it_is_installed() {
    let mut shelf = with_own_recipe(true);
    let id = app("localsend");
    shelf.catalog.last_mut().unwrap().state = State::FilesMissing;
    let item = shelf.item(&id).unwrap();
    let RowEnd::Button(leads) = row_end(&item, &shelf) else {
        panic!("it can be installed again");
    };
    assert_eq!(
        (leads.label.as_str(), leads.act),
        ("Look over", Act::Go(Route::Item(id.clone())))
    );
    for is_looked_up in [false, true] {
        let details = told(&id, |app| {
            app.latest.take_if(|_| !is_looked_up);
        });
        let page = page(&item, &details, &shelf);
        assert_eq!(labels(&page.head), ["Install", "Remove…"]);
        let Head::Buttons(buttons) = &page.head else {
            panic!("nothing runs");
        };
        assert_eq!(buttons[0].blocked.is_none(), is_looked_up);
        assert_eq!(request::of(&buttons[0].act, &shelf).is_some(), is_looked_up);
        assert_eq!(page.missing.is_some(), !is_looked_up);
    }
}

#[test]
fn what_is_not_known_yet_and_what_cannot_be_looked_up_are_told_apart() {
    let mut shelf = shelf();
    let id = app("slack");
    let item = shelf.item(&id).unwrap();
    let missing = |shelf: &Shelf, details: &Loaded<Details>| page(&item, details, shelf).missing;
    assert_eq!(missing(&shelf, &Loaded::Loading), Some(Missing::Reading));
    let not_looked_up = told(&id, |app| app.latest = None);
    assert_eq!(missing(&shelf, &not_looked_up), Some(Missing::Reading));
    let failed = told(&id, |app| {
        app.latest = None;
        app.latest_error = Some("Its maker can't be reached.".into());
    });
    let why = Some(Missing::Failed("Its maker can't be reached.".into()));
    assert_eq!(missing(&shelf, &failed), why);
    shelf.take(Reading::Network { online: false });
    assert_eq!(missing(&shelf, &not_looked_up), None);
}

#[test]
fn offline_only_what_needs_the_network_waits() {
    let mut shelf = with_own_recipe(false);
    shelf.take(Reading::Network { online: false });
    for (id, waits) in [
        (app("slack"), &[true][..]),
        (app("localsend"), &[true, false]),
        (app("google-chrome"), &[true, false, false]),
        (package("krita"), &[false, false]),
        (package("notion"), &[true]),
    ] {
        let Head::Buttons(buttons) = page_of(&shelf, &id).head else {
            panic!("no job runs");
        };
        let blocked: Vec<bool> = buttons.iter().map(|button| button.blocked.is_some()).collect();
        assert_eq!(blocked, waits, "{id:?}");
    }
}

#[test]
fn an_own_recipe_s_place_is_named_whole_with_each_other_place_and_what_it_runs() {
    let shelf = with_own_recipe(false);
    let item = shelf.item(&app("localsend")).unwrap();
    let shared = page(&item, &Loaded::Ready(sample::from_a_shared_site()), &shelf);
    let facts: Vec<_> = facts(&shared);
    assert_eq!(
        facts[0],
        (
            "From",
            "gitlab.example.org/another-person/localsend/-/package_files/downloads/linux/stable/1.18.0",
            "Its checksum is in gitlab.example.org/localsend/checksums/-/raw/main. The files may come from cdn.example.org instead."
        )
    );
    let runs = shared.facts.iter().find(|fact| fact.label == "Runs").unwrap();
    assert_eq!(
        runs.value,
        "These commands from its recipe, which can do anything you can"
    );
    let commands: Vec<&str> = runs.names.as_ref().unwrap().lines().collect();
    assert_eq!(commands.len(), 2);
    assert!(commands[1].ends_with("--name 'My desk'"), "{commands:?}");

    let from = |change: fn(&mut TakenFrom)| {
        let mut from = TakenFrom {
            address: "https://apt.example.org/linux".into(),
            ..TakenFrom::default()
        };
        change(&mut from);
        let told = told(&app("localsend"), |app| {
            app.latest.as_mut().unwrap().taken_from = Some(from);
        });
        let page = page(&item, &told, &shelf);
        page.facts[0].small.clone().unwrap()
    };
    let named = from(|from| {
        from.package = Some(AptPackage {
            name: "tool".into(),
            suite: "stable".into(),
            component: "main".into(),
        });
    });
    assert_eq!(named, "The package tool of stable/main.");
    let elsewhere = from(|from| from.file = Some("https://files.example.org/x/tool.tar.gz".into()));
    assert_eq!(elsewhere, "The file itself is at files.example.org/x/tool.tar.gz.");
    let latest = from(|from| from.latest = Some("https://apt.example.org".into()));
    assert_eq!(latest, "Its latest version is read in apt.example.org.");
}

#[test]
fn an_installed_app_is_from_where_it_came_and_one_that_is_held_says_what_installing_it_again_would_do() {
    let mut shelf = shelf();
    let id = app("localsend");
    shelf.catalog.push(AppItem {
        state: State::Installed,
        opens: Some("localsend.desktop".into()),
        ..sample::own_recipe()
    });
    let item = shelf.item(&id).unwrap();
    let Details::App(mut told) = sample::with_a_changed_recipe() else {
        panic!("LocalSend is a download");
    };
    let shown = |told: &VendorAppDetails, shelf: &Shelf| {
        page(&item, &Loaded::Ready(Details::App(Box::new(told.clone()))), shelf)
    };
    let changed = shown(&told, &shelf);
    let of_the_app = facts(&changed);
    assert_eq!(of_the_app[0].1, "github.com/localsend/localsend");
    assert!(of_the_app.contains(&("Updates", "Not until you install it again", "")));
    assert!(of_the_app.iter().all(|(label, ..)| *label != "Runs"));
    let [panel] = &changed.panels[..] else {
        panic!("one panel: {:?}", changed.panels);
    };
    assert_eq!(panel.title, "Its recipe has changed since you installed it");
    let of_the_recipe: Vec<_> = panel
        .facts
        .iter()
        .map(|fact| (fact.label, fact.value.as_str()))
        .collect();
    assert_eq!(
        of_the_recipe,
        [
            ("From", "downloads.example.org/another-maker/localsend/linux.json"),
            ("Checked by", "The SHA-512 the manifest gives the file"),
            ("Runs", "This command from its recipe, which can do anything you can"),
            ("Adds", "This command for your terminal"),
        ]
    );
    let elsewhere = "The file itself is at files.example.net/localsend/1.18.0/localsend.tar.gz.";
    assert_eq!(panel.facts[0].small.as_deref(), Some(elsewhere));
    assert!(of_the_app.iter().all(|(.., small)| *small != elsewhere));
    let again = panel.button.as_ref().unwrap();
    assert_eq!(
        (again.label.as_str(), &again.act),
        ("Install again", &to_install(&id, Some("2")))
    );
    assert_eq!(
        request::of(&again.act, &shelf),
        Some(JobRequest::Install {
            name: "localsend".into(),
            revision: "1".repeat(64),
            release: Some("2".repeat(64)),
        })
    );
    assert_eq!(request::of(&to_install(&id, None), &shelf), None);

    for (why, title) in [
        (
            HeldBy::RecipeNotNoted,
            "Its recipe may have changed since you installed it",
        ),
        (HeldBy::ReleaseMoved, "Its files come from another place now"),
    ] {
        told.held.as_mut().unwrap().why = why;
        let shown = shown(&told, &shelf);
        assert_eq!(shown.panels[0].title, title);
        assert!(shown.panels[0].words.contains("until you install the app again"));
        assert_eq!(shown.panels[0].facts.len(), of_the_recipe.len());
    }
    told.held = None;
    told.updates_itself = Some(true);
    let by_itself = facts(&shown(&told, &shelf)).contains(&("Updates", "It updates itself", ""));
    assert!(by_itself);
    told.updates_itself = Some(false);
    let as_it_was = shown(&told, &shelf);
    assert_eq!(as_it_was.panels[0].title, "A recipe in your own folder");
    for label in ["Runs", "Adds"] {
        assert!(as_it_was.facts.iter().any(|fact| fact.label == label));
    }
}

#[test]
fn an_update_that_was_found_before_the_recipe_changed_is_not_offered() {
    let mut shelf = with_own_recipe(false);
    let id = app("localsend");
    let own = shelf.catalog.last_mut().unwrap();
    own.state = State::Installed;
    own.opens = Some("localsend.desktop".into());
    let mut ready = shelf.updates.clone();
    ready.apps[0].name = "localsend".into();
    ready.apps[0].release = Some("v1.18.0".into());
    shelf.take(Reading::Updates(ready));
    let item = shelf.item(&id).unwrap();
    assert_eq!(item.state, State::UpdateReady);
    let shown = |is_changed: bool| {
        let Details::App(mut told) = sample::with_a_changed_recipe() else {
            panic!("LocalSend is a download");
        };
        told.held.take_if(|_| !is_changed);
        page(&item, &Loaded::Ready(Details::App(told)), &shelf)
    };
    let says_ready = |page: &AppPage| facts(page).iter().any(|(.., small)| small.contains("is ready"));
    let as_it_was = shown(false);
    assert_eq!(labels(&as_it_was.head), ["Update", "Open", "Remove…"]);
    assert!(says_ready(&as_it_was));
    let changed = shown(true);
    assert_eq!(labels(&changed.head), ["Open", "Remove…"]);
    assert!(!says_ready(&changed));
    assert!(facts(&changed).iter().all(|(label, ..)| *label != "Download"));
}

#[test]
fn an_own_recipe_is_installed_only_from_a_page_that_says_where_it_comes_from() {
    let shelf = with_own_recipe(false);
    let id = app("localsend");
    let item = shelf.item(&id).unwrap();
    let RowEnd::Button(row) = row_end(&item, &shelf) else {
        panic!("its row has a button");
    };
    assert_eq!(
        (row.label.as_str(), row.act),
        ("Look over", Act::Go(Route::Item(id.clone())))
    );
    let can_install = |details: &Loaded<Details>| match page(&item, details, &shelf).head {
        Head::Buttons(buttons) => buttons[0].blocked.is_none(),
        Head::Job(_) => panic!("no job runs"),
    };
    let can_install_again = |change: fn(&mut VendorAppDetails)| {
        let Details::App(mut changed) = sample::with_a_changed_recipe() else {
            panic!("LocalSend is a download");
        };
        change(&mut changed);
        let mut installed = item.clone();
        installed.state = State::Installed;
        let mut panels = page(&installed, &Loaded::Ready(Details::App(changed)), &shelf).panels;
        panels.remove(0).button.unwrap().blocked.is_none()
    };
    assert!(!can_install(&Loaded::Loading));
    assert!(!can_install(&Loaded::Failed("No.".into())));
    let not_looked_up: fn(&mut VendorAppDetails) = |app| app.latest = None;
    let not_found: fn(&mut VendorAppDetails) = |app| {
        app.latest = None;
        app.latest_error = Some("It can't be reached.".into());
    };
    let names_no_release: fn(&mut VendorAppDetails) = |app| app.latest.as_mut().unwrap().id = None;
    for (change, can) in [
        (not_looked_up, false),
        (not_found, false),
        (names_no_release, false),
        (|_| {}, true),
    ] {
        assert_eq!(can_install(&told(&id, change)), can);
        assert_eq!(can_install_again(change), can);
    }
    let slack = shelf.item(&app("slack")).unwrap();
    assert!(matches!(row_end(&slack, &shelf), RowEnd::Button(button) if button.act == to_install(&app("slack"), None)));
}

fn any_item() -> impl Strategy<Value = AppItem> {
    let state = prop::sample::select(vec![State::NotInstalled, State::Installed, State::UpdateReady]);
    let mine = prop::sample::select(vec![
        Mine::No,
        Mine::Own {
            replaces_shipped: false,
        },
        Mine::Own { replaces_shipped: true },
    ]);
    let from = prop::sample::select(vec![
        From::Void,
        From::Maker("Maker".into()),
        From::Place("example.org".into()),
        From::Web("example.org".into()),
    ]);
    let id = prop::sample::select(vec![app("slack"), package("krita")]);
    let needed_by = prop::collection::vec("[a-z]{1,4}", 0..5);
    (id, state, mine, from, needed_by, any::<[bool; 2]>()).prop_map(
        |(id, state, mine, from, needed_by, [opens, has_recipe])| AppItem {
            opens: opens.then(|| "slack.desktop".into()),
            revision: has_recipe.then(|| "0".into()),
            id,
            state,
            mine,
            from,
            needed_by,
            ..sample::own_recipe()
        },
    )
}

proptest! {
    #[test]
    fn a_page_has_at_most_one_primary_act_and_begins_nothing_while_something_runs(
        item in any_item(),
        online in any::<bool>(),
        runs in any::<bool>(),
    ) {
        let mut shelf = SMALL.1.clone();
        shelf.take(Reading::Network { online });
        shelf.take(Reading::Job { app: runs.then(sample::installing), updating: None });
        let page = page(&item, &Loaded::Loading, &shelf);
        let Head::Buttons(mut buttons) = page.head else {
            panic!("another app's job is not this page's");
        };
        buttons.extend(page.panels.into_iter().filter_map(|panel| panel.button));
        prop_assert!(buttons.iter().filter(|button| button.look == Look::Primary).count() <= 1);
        for button in &buttons {
            let is_free = matches!(button.act, Act::Open(_) | Act::Go(Route::Updates));
            prop_assert!(!runs || is_free || button.blocked.is_some(), "{:?}", button);
            prop_assert!(button.name.starts_with(button.label.trim_end_matches('…')), "{:?}", button);
        }
    }
}
