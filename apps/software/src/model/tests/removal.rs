// SPDX-License-Identifier: MIT

use super::{app, details, package, shelf, told};
use crate::model::act::{Act, Route};
use crate::model::item::{ItemId, State};
use crate::model::job::Underway;
use crate::model::page::{Details, Head, page, remove_package_button};
use crate::model::remove::question;
use crate::model::shelf::{Loaded, Reading, Shelf};
use crate::model::system::Why;
use crate::sample;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppProcess};
use proptest::prelude::*;

fn offers_removal(shelf: &Shelf, id: &ItemId) -> bool {
    let item = shelf.item(id).unwrap();
    let Head::Buttons(buttons) = page(&item, &Loaded::Loading, shelf).head else {
        return false;
    };
    buttons
        .iter()
        .any(|button| button.act == Act::Go(Route::Remove(id.clone())))
}

#[test]
fn the_question_offers_the_trash_only_what_the_app_alone_uses() {
    let shelf = shelf();
    let id = app("google-chrome");
    let item = shelf.item(&id).unwrap();
    let asked = question(&item, &details(&id), true, &shelf);
    assert_eq!(asked.title, "Remove Google Chrome?");
    let offer = asked.offer.unwrap();
    assert_eq!(
        offer.words,
        "1.8 GB, including bookmarks, history and saved passwords on this machine"
    );
    assert_eq!(offer.folders, [("~/.config/google-chrome".into(), None)]);
    assert_eq!(asked.notes, Vec::<String>::new());
    let act = |trash| Act::Remove { id: id.clone(), trash };
    assert_eq!(asked.act, act(true));

    let Loaded::Ready(Details::App(chrome)) = details(&id) else {
        panic!("Chrome has details");
    };
    let mut shared = chrome.clone();
    shared.keeps[0].used_by = vec!["brave-browser".into()];
    shared.work = vec!["Notes".into()];
    shared.removes_packages = vec!["libnotify".into()];
    let asked = question(&item, &Loaded::Ready(Details::App(shared)), true, &shelf);
    assert_eq!((asked.offer, asked.act), (None, act(false)));
    assert_eq!(
        asked.notes,
        [
            "Its own settings stay in your home folder.",
            "~/.config/google-chrome stays: Brave uses it too.",
            "Your own work stays in ~/Notes.",
            "Also removes libnotify."
        ]
    );
    let mut unknown = chrome.clone();
    unknown.work = vec!["Notes".into()];
    unknown.removes_packages_error = Some("cannot read ~/.local/share/x: no".into());
    for (error, why) in [
        (
            "Whether what Chrome keeps is its alone is not known, so nothing goes to the Trash: no recipe",
            "Its settings and data stay in your home folder. It isn't known whether another app uses them too.",
        ),
        (
            "The Trash cannot be used: /home/x/.local/share/Trash is not a folder.",
            "Its settings and data stay in your home folder. They can't be moved to the Trash right now.",
        ),
    ] {
        unknown.trash_error = Some(error.into());
        let asked = question(&item, &Loaded::Ready(Details::App(unknown.clone())), true, &shelf);
        assert_eq!((asked.offer, asked.act, asked.blocked), (None, act(false), None));
        let packages = "Any Void packages installed for it stay. It isn't known what else needs them.";
        assert_eq!(asked.notes, [why, "Your own work stays in ~/Notes.", packages]);
    }
    let mut work = chrome;
    work.work = vec![".config/google-chrome/Notes".into()];
    let asked = question(&item, &Loaded::Ready(Details::App(work)), true, &shelf);
    assert_eq!((asked.offer, asked.act), (None, act(false)));
}

#[test]
fn the_question_about_a_void_app_names_its_packages_and_services_and_what_stays_on_the_machine() {
    let mut shelf = shelf();
    let id = app("tailscale");
    let at = shelf.catalog.iter().position(|app| app.id == id).unwrap();
    shelf.catalog[at].state = State::Installed;
    let asked = |change: &dyn Fn(&mut VendorAppDetails)| {
        let details = told(&id, |app| {
            app.removes_packages = vec!["tailscale".into()];
            app.setup.as_mut().unwrap().turns_off = vec!["tailscaled".into()];
            change(app);
        });
        question(&shelf.item(&id).unwrap(), &details, false, &shelf)
    };
    let stays = "This machine's sign-in stays, in /var/lib/tailscale.";
    let plain = asked(&|_| {});
    assert_eq!((plain.offer, plain.blocked), (None, None));
    let goes = [
        stays,
        "Turns off its service tailscaled.",
        "Removes the Void package tailscale.",
    ];
    assert_eq!(plain.notes, goes);
    let several = asked(&|app| {
        app.setup.as_mut().unwrap().stays = None;
        app.setup.as_mut().unwrap().turns_off.push("other".into());
        app.removes_packages.push("client".into());
    });
    assert_eq!(
        several.notes,
        [
            "Its own settings stay in your home folder.",
            "Turns off its services tailscaled and other.",
            "Removes the Void packages tailscale and client."
        ]
    );
    let needed = asked(&|app| app.setup.as_mut().unwrap().needed_by = vec!["netbird".into()]);
    assert_eq!(
        (needed.blocked.as_deref(), needed.notes),
        (Some("netbird needs it."), vec![])
    );
    let unknown = asked(&|app| app.removes_packages_error = Some("cannot read".into()));
    assert_eq!(
        unknown.blocked.as_deref(),
        Some("It isn't known what else needs it, so it can't be removed right now.")
    );
}

#[test]
fn several_folders_have_a_size_each_and_none_is_known_until_it_is_measured() {
    let shelf = shelf();
    let id = app("google-chrome");
    let item = shelf.item(&id).unwrap();
    let blocked = |trash| question(&item, &Loaded::Loading, trash, &shelf).blocked;
    assert_eq!(blocked(false), None);
    let still = "What would go to the Trash is still being measured.";
    assert_eq!(blocked(true).as_deref(), Some(still));
    let blocked = |details: &Loaded<Details>, trash| question(&item, details, trash, &shelf).blocked;
    assert_eq!(blocked(&details(&id), false), None);
    let runs = blocked(&details(&id), true);
    assert_eq!(runs.as_deref(), Some("Close Google Chrome first."));
    let process = |pid, command: &str| VendorAppProcess {
        pid,
        command: command.into(),
    };
    let others = [
        process(8, "/usr/bin/tail -f /home/alex/.config/google-chrome/secret"),
        process(9, "-bash"),
        process(10, "tail notes"),
    ];
    let held = |own: bool| {
        let others = others.clone();
        move |app: &mut VendorAppDetails| {
            app.trash_waits_for.retain(|_| own);
            app.trash_waits_for.extend(others);
        }
    };
    assert_eq!(blocked(&told(&id, held(true)), true), runs);
    assert_eq!(
        blocked(&told(&id, held(false)), true).as_deref(),
        Some("Close tail and bash first, so nothing writes to the folders of Google Chrome.")
    );
    let closed = |app: &mut VendorAppDetails| app.trash_waits_for.clear();
    assert_eq!(blocked(&told(&id, closed), true), None);
    let kept = |app: &mut VendorAppDetails| app.trash_error = Some("The Trash cannot be used.".into());
    assert_eq!(blocked(&told(&id, kept), true), None);
    let measuring = question(&item, &Loaded::Loading, false, &shelf).offer.unwrap();
    assert_eq!((measuring.words.as_str(), measuring.folders), ("Measuring…", vec![]));
    let Loaded::Ready(Details::App(mut two)) = details(&id) else {
        panic!("Chrome has details");
    };
    let mut second = two.keeps[0].clone();
    second.path = ".local/state/agent/google-chrome".into();
    second.bytes = Some(200_000_000);
    two.keeps.push(second);
    two.holds = None;
    let offer = question(&item, &Loaded::Ready(Details::App(two)), false, &shelf)
        .offer
        .unwrap();
    assert_eq!(offer.words, "2.0 GB. Everything it saved in your home folder");
    assert_eq!(
        offer.folders,
        [
            ("~/.config/google-chrome".into(), Some("1.8 GB".into())),
            ("~/.local/state/agent/google-chrome".into(), Some("200 MB".into())),
        ]
    );
}

#[test]
fn a_question_that_a_link_asks_of_what_has_to_stay_cannot_be_answered_with_remove() {
    let mut shelf = shelf();
    let blocked = |shelf: &Shelf, id: ItemId| question(&shelf.item(&id).unwrap(), &details(&id), true, shelf).blocked;
    assert_eq!(blocked(&shelf, package("git")).as_deref(), Some("Part of CrowbarOS."));
    assert_eq!(blocked(&shelf, package("mesa")).as_deref(), Some("mpv needs it."));
    assert_eq!(blocked(&shelf, app("slack")).as_deref(), Some("It isn't installed."));
    assert_eq!(blocked(&shelf, package("krita")), None);
    shelf.take(Reading::Job {
        app: None,
        updating: Some(Underway::of(&[])),
    });
    assert_eq!(
        blocked(&shelf, package("krita")).as_deref(),
        Some("An update is running. One at a time.")
    );
}

#[test]
fn a_system_package_leads_to_its_own_question_or_to_its_apps() {
    let mut shelf = shelf();
    let leads_to =
        |shelf: &Shelf, name: &str| remove_package_button(shelf.package(name).unwrap(), shelf).map(|button| button.act);
    let ask = |id| Some(Act::Go(Route::Remove(id)));
    assert_eq!(leads_to(&shelf, "krita"), ask(package("krita")));
    assert_eq!(leads_to(&shelf, "Signal-Desktop"), ask(app("signal")));
    assert_eq!(leads_to(&shelf, "mesa"), None);
    shelf.take(Reading::Job {
        app: Some(sample::installing()),
        updating: None,
    });
    let krita = remove_package_button(shelf.package("krita").unwrap(), &shelf).unwrap();
    assert_eq!(
        krita.blocked.as_deref(),
        Some("Spotify is being installed. One at a time.")
    );
}

proptest! {
    #[test]
    fn a_package_that_something_needs_is_offered_for_removal_nowhere(
        why in prop::sample::select(vec![Why::PartOfCrowbar, Why::NeededByOthers, Why::Added, Why::NotNeeded]),
        others in prop::collection::vec("[a-z]{1,6}", 1..6),
    ) {
        let mut there = sample::packages();
        let at = there.rows.iter().position(|row| row.name == "krita").unwrap();
        there.rows[at].why = why;
        there.rows[at].needed_by = if why == Why::NeededByOthers { others } else { Vec::new() };
        let mut shelf = Shelf::default();
        shelf.take(Reading::Packages(Loaded::Ready(there)));
        let id = package("krita");
        let item = shelf.item(&id).unwrap();
        let can_go = why.can_be_removed();
        prop_assert_eq!(offers_removal(&shelf, &id), can_go);
        prop_assert_eq!(remove_package_button(shelf.package("krita").unwrap(), &shelf).is_some(), can_go);
        prop_assert_eq!(question(&item, &Loaded::Loading, false, &shelf).blocked.is_none(), can_go);
    }
}
