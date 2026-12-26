// SPDX-License-Identifier: MIT

use super::item::{AppItem, FILES_MISSING, From, State};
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
    let version = match app.from {
        From::Void => version
            .rsplit_once('_')
            .map_or(version.as_str(), |(version, _)| version),
        From::Maker(_) | From::Place(_) | From::Web(_) => version,
    };
    format!("{} · {version}", app.from.words())
}
