// SPDX-License-Identifier: MIT

mod agent;
mod form;
mod jobs;
mod pages;
mod removal;
mod restore;
mod searches;
mod setup;
mod websites;

use super::act::{Act, Route};
use super::item::{ItemId, State};
use super::page::{Button, Details, Head, RowEnd, row_end};
use super::shelf::{Loaded, Part, Reading, Shelf, VoidRow};
use super::{discover, installed};
use crate::calls::Machine;
use crate::sample::{self, app, scripted::Scripted};
use crowbar_actions::vendor_apps::VendorAppDetails;
use crowbar_actions::vendor_apps::catalog::void_apps::PackagedApp;
use proptest::prelude::*;
use std::path::Path;
use std::sync::LazyLock;

fn shelf() -> Shelf {
    shelf_of(&Scripted::new(Path::new("")))
}

fn shelf_of(machine: &Scripted) -> Shelf {
    let mut shelf = Shelf::default();
    for part in Part::ALL {
        assert_eq!(shelf.take(machine.read(part)), []);
    }
    shelf
}

fn this_boot() -> String {
    let id = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").unwrap();
    id.trim().to_owned()
}

fn details(id: &ItemId) -> Loaded<Details> {
    sample::details(id).ok_or_else(String::new).into()
}

fn packaged(name: &str) -> Box<PackagedApp> {
    Box::new(PackagedApp {
        entry: "app.desktop".into(),
        name: name.into(),
        line: String::new(),
        categories: Vec::new(),
        icon: None,
    })
}

fn told(id: &ItemId, change: impl FnOnce(&mut VendorAppDetails)) -> Loaded<Details> {
    let Loaded::Ready(Details::App(mut told)) = details(id) else {
        panic!("{id:?} is an app");
    };
    change(&mut told);
    Loaded::Ready(Details::App(told))
}

fn to_install(id: &ItemId, release: Option<&str>) -> Act {
    Act::Install {
        id: id.clone(),
        release: release.map(|digit| digit.repeat(64)),
    }
}

fn labels(head: &Head) -> Vec<&str> {
    match head {
        Head::Job(_) => vec!["job"],
        Head::Buttons(buttons) => buttons.iter().map(|button| button.label.as_str()).collect(),
    }
}

fn package(name: &str) -> ItemId {
    ItemId::Package(name.into())
}

#[test]
fn a_count_keeps_its_digits_and_has_a_comma_before_each_three() {
    for count in (0..5_000).chain([14_917, 100_000, 1_000_000, usize::MAX]) {
        let words = super::system::count_words(count);
        assert_eq!(words.replace(',', ""), count.to_string());
        assert!(words.split(',').skip(1).all(|part| part.len() == 3), "{words}");
        assert!((1..=3).contains(&words.split(',').next().unwrap().len()), "{words}");
    }
}

#[test]
fn an_installed_app_has_its_version_its_size_and_the_update_that_is_ready() {
    let shelf = shelf();
    let chrome = shelf.item(&app("google-chrome")).unwrap();
    assert_eq!(chrome.state, State::UpdateReady);
    assert_eq!(installed::line(&chrome), "From Google · 158.0.8104.71");
    assert_eq!(chrome.bytes, Some(470_000_000));
    assert_eq!(chrome.spoken(), "Google Chrome, Google's web browser, installed");
}

static SMALL: LazyLock<(Scripted, Shelf)> = LazyLock::new(|| {
    let machine = Scripted::new(Path::new(""));
    let krita = VoidRow::new("krita".into(), "6.0.5.1_1".into(), "Painting".into());
    machine.set(Part::Void, Reading::Void(Loaded::Ready(vec![krita])));
    let shelf = shelf_of(&machine);
    (machine, shelf)
});

proptest! {
    #[test]
    fn the_parts_read_in_any_order_and_any_number_of_times_give_the_same_shelf(
        order in Just(Part::ALL.to_vec()).prop_shuffle(),
        again in prop::collection::vec(prop::sample::select(Part::ALL.to_vec()), 0..5),
    ) {
        let mut other = Shelf::default();
        for part in again.into_iter().chain(order) {
            other.take(SMALL.0.read(part));
        }
        prop_assert!(other == SMALL.1);
    }
}

#[test]
fn a_job_that_ends_has_what_it_changed_read_again_and_nothing_else_begins_before() {
    let mut shelf = shelf();
    let job = |app| Reading::Job { app, updating: None };
    assert_eq!(shelf.take(job(Some(sample::installing()))), []);
    assert!(shelf.is_busy());
    assert_eq!(
        row_end(&shelf.item(&app("spotify")).unwrap(), &shelf),
        RowEnd::Percent(62)
    );
    let RowEnd::Button(Button { blocked, .. }) = row_end(&shelf.item(&app("slack")).unwrap(), &shelf) else {
        panic!("Slack can be installed");
    };
    assert_eq!(blocked.as_deref(), Some("Spotify is being installed. One at a time."));
    assert_eq!(
        shelf.take(job(None)),
        [Part::Catalog, Part::Installed, Part::Packages, Part::Updates]
    );
}

#[test]
fn discover_shows_every_shipped_app_once_and_leaves_out_the_persons_own() {
    let mut shelf = shelf();
    let shipped = shelf.catalog.len();
    shelf.catalog.push(sample::own_recipe());
    let shown = |only| -> usize { discover::groups(&shelf, only).iter().map(|(_, apps)| apps.len()).sum() };
    assert_eq!(shown(None), shipped);
    let by_group: usize = crowbar_actions::vendor_apps::recipe::Group::ALL
        .map(|group| shown(Some(group)))
        .iter()
        .sum();
    assert_eq!(by_group, shipped);
}

#[test]
fn a_link_leads_to_its_page() {
    use super::links::{Opening, opening};
    let at = |link: &str| opening(Some(link));
    assert_eq!(opening(None), Opening::WhereNeeded);
    assert_eq!(
        at("crowbar-packages://app/spotify"),
        Opening::At(Route::Item(app("spotify")))
    );
    assert_eq!(at("crowbar-packages://nothing"), Opening::Nowhere);
    assert_eq!(
        at("crowbar-packages://entry/firefox.desktop/remove"),
        Opening::RemoveOwnerOf("firefox.desktop".into())
    );
}

#[test]
fn an_app_from_void_is_one_app_wherever_it_is_listed() {
    let mut shelf = shelf();
    let machine = Scripted::new(Path::new(""));
    let Reading::Packages(Loaded::Ready(mut there)) = machine.read(Part::Packages) else {
        panic!("the packages are read");
    };
    let as_an_app = |name: &str, title: &str| {
        let mut added = shelf.item(&package(name)).unwrap();
        added.name = title.into();
        added.opens = Some(format!("{name}.desktop"));
        added
    };
    there.apps = vec![as_an_app("krita", "Krita"), as_an_app("Signal-Desktop", "Signal")];
    shelf.take(Reading::Packages(Loaded::Ready(there)));
    let names: Vec<&str> = installed::apps(&shelf).iter().map(|app| app.name.as_str()).collect();
    assert_eq!(
        names,
        ["Ghostty", "Google Chrome", "Krita", "Linear", "Obsidian", "Signal"]
    );
    let krita = shelf.item(&package("krita")).unwrap();
    assert_eq!(installed::line(&krita), "From Void · 6.0.5.1");
}
