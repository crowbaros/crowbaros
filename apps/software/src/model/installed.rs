// SPDX-License-Identifier: MIT

use super::item::{AppItem, FILES_MISSING, State};
use super::setup::of_the_app;
use super::shelf::Shelf;

pub const PART_OF_THE_SYSTEM: &str =
    "Files, Editor and the other apps that come with CrowbarOS aren't listed. They are part of the system.";

pub const NOTHING_YET: &str = "Nothing yet";
pub const WHAT_COMES_HERE: &str = "The apps you add are listed here, each with a way to remove it.";

/// The apps the person added, by name.
pub fn apps(shelf: &Shelf) -> Vec<&AppItem> {
    let mut apps: Vec<_> = shelf.apps().filter(|app| app.can_be_removed()).collect();
    apps.sort_by_key(|app| app.name.to_lowercase());
    apps
}

pub fn count_words(count: usize) -> String {
    match count {
        1 => "1 app you added".into(),
        _ => format!("{count} apps you added"),
    }
}

/// What a row says under an app's name: `From Google · 158.0.8104.71`, or
/// `Web app`.
pub fn line(app: &AppItem) -> String {
    if app.state == State::FilesMissing {
        return FILES_MISSING.into();
    }
    if app.has_no_recipe() || app.names_its_host() {
        return app.line.clone();
    }
    let Some(version) = &app.version else {
        return app.from.words();
    };
    format!("{} · {}", app.from.words(), of_the_app(&app.from, version))
}

/// [`line`], and that part of the app's setup is not done where that is so.
pub fn line_with_setup(app: &AppItem, shelf: &Shelf) -> String {
    if shelf.has_setup_left(app) == Some(true) {
        format!("{} · Not fully set up", line(app))
    } else {
        line(app)
    }
}
