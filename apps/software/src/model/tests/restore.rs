// SPDX-License-Identifier: MIT

use super::{app, details, package, shelf, told};
use crate::model::item::{From, ItemId, State};
use crate::model::job::{Ended, How, JobView};
use crate::model::page::{
    Button, Details, Head, Panel, RowEnd, Sign, package_end, page, remove_button, remove_package_button, row_end,
};
use crate::model::remove::question;
use crate::model::shelf::{InstalledPackages, Loaded, Reading, Shelf};
use crate::model::system::READING;
use crate::sample;
use crowbar_actions::snapshots::RESTORE_WAITS;
use crowbar_actions::vendor_apps::recipe::RootCommand;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppSystem};

const WAITS: Option<&str> = Some(RESTORE_WAITS);

fn going_back() -> Shelf {
    let mut shelf = shelf();
    shelf.goes_back = true;
    shelf
}

fn why(end: RowEnd) -> Option<String> {
    match end {
        RowEnd::Button(button) => button.blocked,
        other => panic!("there is a button: {other:?}"),
    }
}

fn buttons(shelf: &Shelf, id: &ItemId, told: &Loaded<Details>) -> Vec<Button> {
    match page(&shelf.item(id).unwrap(), told, shelf).head {
        Head::Buttons(buttons) => buttons,
        Head::Job(_) => panic!("no job runs"),
    }
}

#[test]
fn only_what_the_restart_would_undo_waits_for_it() {
    let shelf = going_back();
    let mut waits = 0;
    for item in shelf.catalog.iter().filter(|item| item.can_be_installed()) {
        let is_undone = item.from == From::Void || item.id == app("spotify");
        waits += usize::from(is_undone);
        let expected = WAITS.filter(|_| is_undone);
        assert_eq!(why(row_end(item, &shelf)).as_deref(), expected, "{}", item.name);
        let on_its_page = &buttons(&shelf, &item.id, &details(&item.id))[0];
        assert_eq!(on_its_page.blocked.as_deref(), expected, "{}", item.name);
    }
    assert!(waits > 5, "{waits}");
    assert_eq!(why(package_end("notion", &shelf)).as_deref(), WAITS);
    for item in shelf.apps().filter(|item| item.is_installed()) {
        let remove = remove_button(item, &shelf).unwrap();
        let expected = WAITS.filter(|_| item.from == From::Void);
        assert_eq!(remove.blocked.as_deref(), expected, "{}", item.name);
        let RowEnd::Button(open) = row_end(item, &shelf) else {
            panic!("{} opens", item.name);
        };
        assert_eq!(open.blocked, None, "{}", item.name);
    }
    let rows = shelf.packages.ready().unwrap().iter();
    let blocked: Vec<_> = rows.filter_map(|row| remove_package_button(row, &shelf)).collect();
    assert!(!blocked.is_empty());
    assert!(blocked.iter().all(|button| button.blocked.as_deref() == WAITS));
}

#[test]
fn an_app_from_its_maker_waits_only_while_a_package_it_needs_is_missing_or_root_changes_files() {
    let mut shelf = going_back();
    let spotify = shelf.item(&app("spotify")).unwrap();
    let mut rows = shelf.packages.ready().unwrap().clone();
    let one = rows[0].clone();
    rows.extend(spotify.needs.iter().map(|name| crate::model::system::SystemRow {
        name: name.clone(),
        ..one.clone()
    }));
    shelf.take(Reading::Packages(Loaded::Ready(InstalledPackages {
        rows,
        ..InstalledPackages::default()
    })));
    assert_eq!(why(row_end(&spotify, &shelf)), None);
    let is_it = |item: &&mut crate::model::item::AppItem| item.id == spotify.id;
    shelf.catalog.iter_mut().find(is_it).unwrap().has_root_change_files = true;
    assert_eq!(why(row_end(&spotify, &shelf)).as_deref(), WAITS);
}

#[test]
fn a_job_comes_before_the_restart_and_the_restart_before_the_network() {
    let mut shelf = going_back();
    let blocked = |shelf: &Shelf, id| why(row_end(&shelf.item(&app(id)).unwrap(), shelf)).unwrap();
    shelf.take(Reading::Network { online: false });
    assert_eq!(blocked(&shelf, "kdenlive"), RESTORE_WAITS);
    assert_eq!(blocked(&shelf, "slack"), "It waits for the network.");
    shelf.take(Reading::Job {
        app: Some(sample::installing()),
        updating: None,
    });
    assert_eq!(
        blocked(&shelf, "kdenlive"),
        "Spotify is being installed. One at a time."
    );
}

#[test]
fn the_rest_of_a_setup_waits_for_the_restart() {
    let mut shelf = going_back();
    let id = app("tailscale");
    let tailscale = shelf.catalog.iter_mut().find(|item| item.id == id).unwrap();
    tailscale.state = State::Installed;
    let unfinished = told(&id, |app| {
        app.installed = true;
        app.missing_packages.clear();
        app.setup.as_mut().unwrap().unfinished = true;
    });
    let finish = &buttons(&shelf, &id, &unfinished)[0];
    assert_eq!(
        (finish.label.as_str(), finish.blocked.as_deref()),
        ("Finish setup", WAITS)
    );
}

#[test]
fn beside_the_restore_no_panel_leads_to_updates_and_an_update_that_waits_is_told_once() {
    let mut shelf = going_back();
    let mut krita = shelf.item(&package("krita")).unwrap();
    krita.state = State::UpdateReady;
    let titles_and_buttons = |shelf: &Shelf| -> Vec<(String, Option<String>)> {
        let panels = page(&krita, &details(&krita.id), shelf).panels.into_iter();
        panels
            .map(|panel| (panel.title, panel.button.map(|button| button.label)))
            .collect()
    };
    let ready = "An update is ready".to_owned();
    assert_eq!(titles_and_buttons(&shelf), [(ready.clone(), None)]);
    let failed = JobView {
        item: krita.id.clone(),
        name: "krita".into(),
        ended: Some(Ended {
            how: How::Failed,
            why: Some("The system has to be updated first. Open Updates to do that, then try again.".into()),
            notes: Vec::new(),
            printed: None,
        }),
        ..sample::installing()
    };
    shelf.take(Reading::Job {
        app: Some(failed),
        updating: None,
    });
    for goes_back in [true, false] {
        shelf.goes_back = goes_back;
        let leads = (!goes_back).then(|| "See updates".to_owned());
        let told = titles_and_buttons(&shelf);
        assert_eq!(told.len(), 1, "{told:?}");
        assert_eq!(told[0].1, leads);
    }
    shelf.take(Reading::Job {
        app: None,
        updating: None,
    });
    assert_eq!(titles_and_buttons(&shelf), [(ready, Some("See updates".into()))]);
}

fn asked(shelf: &Shelf, id: &ItemId, told: &Loaded<Details>) -> Option<String> {
    question(&shelf.item(id).unwrap(), told, false, shelf).blocked
}

#[test]
fn a_removal_waits_only_where_it_takes_something_from_the_system() {
    let shelf = going_back();
    let chrome = app("google-chrome");
    let system = |in_place: Option<&str>, changing| VendorAppSystem {
        folder: Some("/opt/chrome".into()),
        release: None,
        files: None,
        programs: Vec::new(),
        groups: Vec::new(),
        in_place: in_place.map(String::from),
        changing,
        error: None,
    };
    type Change = Box<dyn FnOnce(&mut VendorAppDetails)>;
    let command = RootCommand {
        argv: vec!["/usr/bin/true".into()],
        cwd: "/".into(),
    };
    let cases: [(Change, Option<&str>); 6] = [
        (Box::new(|_| {}), None),
        (Box::new(|app| app.removes_packages = vec!["libnotify".into()]), WAITS),
        (Box::new(move |app| app.root_remove = vec![command]), WAITS),
        (Box::new(move |app| app.system = Some(system(None, false))), None),
        (Box::new(move |app| app.system = Some(system(Some("1"), false))), WAITS),
        (Box::new(move |app| app.system = Some(system(None, true))), WAITS),
    ];
    for (change, waits) in cases {
        let told = told(&chrome, change);
        assert_eq!(asked(&shelf, &chrome, &told).as_deref(), waits);
    }
    assert_eq!(asked(&shelf, &chrome, &Loaded::Loading).as_deref(), Some(READING));
    let failed = Loaded::Failed("It can't be looked up right now.".into());
    assert_eq!(asked(&shelf, &chrome, &failed), None);
    for id in [app("signal"), package("krita")] {
        for told in [Loaded::Loading, details(&id)] {
            assert_eq!(asked(&shelf, &id, &told).as_deref(), WAITS, "{id:?}");
        }
    }
    let linear = app("linear");
    assert_eq!(asked(&shelf, &linear, &details(&linear)), None);
}

#[test]
fn what_a_job_says_besides_the_restart_stays_beside_the_restore() {
    let of = |words: &str| Panel {
        title: "Tailscale isn't fully set up".into(),
        words: words.into(),
        sign: Sign::Alert,
        facts: Vec::new(),
        button: None,
        printed: None,
    };
    for (words, left) in [
        (RESTORE_WAITS.to_owned(), "Tailscale isn't fully set up."),
        (
            format!("{RESTORE_WAITS} Its service is off."),
            "Tailscale isn't fully set up. Its service is off.",
        ),
        (
            format!("Some is gone. {RESTORE_WAITS} It still runs."),
            "Tailscale isn't fully set up. Some is gone. It still runs.",
        ),
        ("It failed.".into(), "Tailscale isn't fully set up. It failed."),
    ] {
        assert_eq!(of(&words).beside_the_restore().in_a_line(), left);
    }
}
