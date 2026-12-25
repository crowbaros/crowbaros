// SPDX-License-Identifier: MIT

use super::{SMALL, app, details, labels, package, shelf, told};
use crate::model::act::{Act, Route};
use crate::model::item::{AppItem, From, ItemId, Mine, State};
use crate::model::job::{Ended, How, JobView};
use crate::model::page::{AppPage, Details, Fact, Head, Look, Missing, Panel, page};
use crate::model::request;
use crate::model::shelf::{Loaded, Reading, Shelf};
use crate::sample;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppSetup};
use proptest::prelude::*;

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
fn the_page_of_a_void_app_says_nothing_of_a_maker_a_home_folder_or_a_terminal() {
    let shelf = shelf();
    let id = app("tailscale");
    let item = shelf.item(&id).unwrap();
    let page_with = |change: &dyn Fn(&mut VendorAppDetails)| page(&item, &told(&id, change), &shelf);
    let from = (
        "From",
        "Void Linux",
        "Signed by Void, the system CrowbarOS is built on.",
    );
    let shown = page_with(&|_| {});
    assert_eq!((labels(&shown.head), &shown.missing), (vec!["Install"], &None));
    assert_eq!(
        facts(&shown),
        [
            from,
            ("Version", "1.106.4", ""),
            ("Download", "19 MB", ""),
            ("Needs", "Your yes once, to install it and set it up", ""),
        ]
    );
    let plain = page_with(&|app| {
        app.setup = Some(VendorAppSetup::default());
        app.missing_packages = vec!["tailscale".into(), "client".into()];
        app.missing_packages_bytes = Some(1_000);
    });
    assert_eq!(
        facts(&plain)[3..],
        [
            ("Also adds", "1 Void package", "client"),
            ("Needs", "Your yes once, to install a system package", ""),
        ]
    );

    let mut there = shelf;
    let at = there.catalog.iter().position(|app| app.id == id).unwrap();
    there.catalog[at].state = State::Installed;
    let installed = |there: &Shelf, needed_by: &[&str]| {
        let details = told(&id, |app| {
            app.installed = true;
            app.version = Some("1.106.4_1".into());
            app.setup.as_mut().unwrap().needed_by = needed_by.iter().map(|name| (*name).into()).collect();
        });
        page(&there.item(&id).unwrap(), &details, there)
    };
    let shown = installed(&there, &[]);
    assert_eq!(labels(&shown.head), ["Remove…"]);
    assert_eq!(facts(&shown), [from, ("Version", "1.106.4_1", "")]);
    let shown = installed(&there, &["CrowbarOS"]);
    assert_eq!(labels(&shown.head), [""; 0]);
    assert_eq!(facts(&shown).last(), Some(&("Stays", "Part of CrowbarOS", "")));

    there.catalog[at].revision = None;
    let [panel] = &installed(&there, &[]).panels[..] else {
        panic!("its recipe cannot be used");
    };
    assert_eq!(
        panel.words,
        "It still works, and it is updated with the system. You can remove it."
    );
}

fn installing_tailscale(ended: Option<(How, Option<&str>)>) -> Reading {
    let app = JobView {
        item: app("tailscale"),
        name: "Tailscale".into(),
        ended: ended.map(|(how, why)| Ended {
            how,
            why: why.map(Into::into),
            notes: Vec::new(),
            printed: None,
        }),
        ..sample::installing()
    };
    Reading::Job {
        app: Some(app),
        updating: None,
    }
}

#[test]
fn a_void_app_whose_setup_is_unfinished_is_told_as_installed_and_can_be_finished_however_the_last_job_ended() {
    const FAILED: &str = "Batch failed at act 2 of 3: no answer. Tailscale is installed, and its setup is unfinished.";
    const NO: &str = "The answer was no, so nothing was changed.";
    const CUT_SHORT: &str = "It was cut short before it was done. Try it again.";
    const LEFT: (&str, &str) = (
        "Tailscale isn't fully set up",
        "Part of its setup is not done. Install it again to finish that.",
    );
    let id = app("tailscale");
    let mut shelf = shelf();
    let at = shelf.catalog.iter().position(|app| app.id == id).unwrap();
    let panels = |shelf: &Shelf, installed: bool, unfinished: bool| {
        let details = told(&id, |app| {
            app.installed = installed;
            app.setup.as_mut().unwrap().unfinished = unfinished;
        });
        page(&shelf.item(&id).unwrap(), &details, shelf).panels
    };
    let words = |panels: &[Panel]| -> Vec<(String, String)> {
        let of_one = |panel: &Panel| (panel.title.clone(), panel.words.clone());
        panels.iter().map(of_one).collect()
    };
    let said = |title: &str, words: &str| vec![(title.to_owned(), words.to_owned())];
    for (ended, why) in [
        (None, None),
        (Some((How::Done, None)), None),
        (Some((How::Failed, Some(FAILED))), Some(FAILED)),
        (Some((How::CalledOff, Some(NO))), Some(NO)),
        (Some((How::CalledOff, None)), None),
        (Some((How::CutShort, Some(CUT_SHORT))), Some(CUT_SHORT)),
    ] {
        shelf.job = None;
        if ended.is_some() {
            shelf.take(installing_tailscale(ended));
        }
        shelf.catalog[at].state = State::NotInstalled;
        let before = panels(&shelf, false, false);
        assert_eq!(
            words(&before),
            why.map_or_else(Vec::new, |why| said("Tailscale wasn't installed", why)),
            "{ended:?}"
        );
        assert!(before.iter().all(|panel| panel.button.is_none()), "{ended:?}");

        shelf.catalog[at].state = State::Installed;
        let left = panels(&shelf, true, true);
        let told_now = why.map_or_else(|| said(LEFT.0, LEFT.1), |why| said("Tailscale is installed", why));
        assert_eq!(words(&left), told_now, "{ended:?}");
        let again = left[0].button.as_ref().unwrap();
        assert_eq!(
            (again.name.as_str(), again.look, &again.act),
            ("Install Tailscale again", Look::Plain, &Act::Install(id.clone()))
        );
        assert!(request::of(&again.act, &shelf).is_some());

        let whole = panels(&shelf, true, false);
        assert_eq!(
            words(&whole),
            why.map_or_else(Vec::new, |why| said("Tailscale is installed", why)),
            "{ended:?}"
        );
        assert!(whole.iter().all(|panel| panel.button.is_none()), "{ended:?}");
    }

    shelf.take(installing_tailscale(None));
    assert_eq!(panels(&shelf, true, true), [], "it is being finished");
    shelf.job = None;
    shelf.catalog[at].revision = None;
    let refused = panels(&shelf, true, true);
    assert_eq!(refused.len(), 1);
    assert_eq!(refused[0].button, None, "no recipe can finish it");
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
                "The project's own releases on GitHub."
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
    assert_eq!(labels(&krita.head), ["Remove…"]);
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
        ("krita", &["Remove…"], None),
        ("notion", &["Install"], None),
    ] {
        let page = page_of(&shelf, &package(name));
        assert!(page.is_technical);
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
            crate::model::shelf::InstalledPackages { rows, apps: Vec::new() },
        )));
        let page = page_of(&shelf, &package("mesa"));
        assert_eq!(page.facts.last().unwrap().value, words);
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
    assert_eq!(item.label(), "LocalSend (localsend)");
    let page = page(&item, &refused, &shelf);
    assert_eq!(labels(&page.head), ["Open", "Remove…"]);
    let panel = &page.panels[0];
    assert_eq!(panel.title, "Its recipe can't be used");
    assert!(panel.words.starts_with(why), "{}", panel.words);
    assert_eq!((page.missing, page.recipe), (None, None));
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
        (package("krita"), &[false]),
        (package("notion"), &[true]),
    ] {
        let Head::Buttons(buttons) = page_of(&shelf, &id).head else {
            panic!("no job runs");
        };
        let blocked: Vec<bool> = buttons.iter().map(|button| button.blocked.is_some()).collect();
        assert_eq!(blocked, waits, "{id:?}");
    }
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
