// SPDX-License-Identifier: MIT
//! A made-up machine for the gallery and the tests: the apps, versions and
//! sizes of the design's pictures, and a [`Scripted`](scripted::Scripted)
//! [`Machine`](crate::calls::Machine) that answers with them.

mod apps;
mod details;
mod packaged;
pub mod scripted;
pub mod updates;

pub use apps::{catalog, installed, own_recipe, own_website, packages, packages_with, void, void_from};
pub use details::{details, details_from};

use crate::model::item::ItemId;
use crate::model::job::{Doing, JobView};

pub(crate) const MB: u64 = 1_000_000;

pub fn app(name: &str) -> ItemId {
    ItemId::App(name.into())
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
    }
}
