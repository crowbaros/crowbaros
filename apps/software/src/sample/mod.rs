// SPDX-License-Identifier: MIT
//! A made-up machine for the gallery and the tests: the apps, versions and
//! sizes of the design's pictures, and a [`Scripted`](scripted::Scripted)
//! [`Machine`](crate::calls::Machine) that answers with them.

mod apps;
mod details;
mod packaged;
pub mod scripted;
pub mod updates;

pub use apps::{
    catalog, found_by_the_agent, installed, own_recipe, own_website, packages, packages_with, void, void_from,
};
pub use details::{details, details_from, from_a_shared_site, with_a_changed_recipe, with_a_moved_release};

use crate::model::item::ItemId;
use crate::model::job::{Doing, JobView};
use crowbar_vendor_apps::Website;
use std::path::Path;

pub(crate) const MB: u64 = 1_000_000;

pub fn app(name: &str) -> ItemId {
    ItemId::App(name.into())
}

/// Google Calendar as it is found at its address, with the picture that
/// `icons` has for it.
pub fn website(icons: &Path) -> Website {
    Website {
        address: "https://calendar.google.com/".into(),
        name: "Google Calendar".into(),
        icon: std::fs::read(icons.join("google-calendar.png")).ok(),
        unread: None,
    }
}

/// That website on its way in.
pub fn adding() -> JobView {
    JobView {
        name: "Google Calendar (calendar.google.com)".into(),
        doing: Doing::Add,
        stage: "Looking it up",
        percent: None,
        item: ItemId::Website("https://calendar.google.com/".into()),
        ..installing()
    }
}

/// Spotify on its way in, at 62%.
pub fn installing() -> JobView {
    JobView {
        job: "1798211100-7".into(),
        item: app("spotify"),
        name: "Spotify".into(),
        doing: Doing::Install,
        stage: "Downloading",
        percent: Some(62),
        can_stop: true,
        ended: None,
        next: None,
    }
}
