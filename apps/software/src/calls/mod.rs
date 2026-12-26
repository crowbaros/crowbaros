// SPDX-License-Identifier: MIT
//! What the window asks of the machine. [`Machine`] is the port, and
//! [`ThisMachine`] carries it out through CrowbarOS's actions.

mod catalog;
mod database;
pub mod icons;
mod jobs;
mod packages;
mod step;
pub mod website;

use crate::model::failure::said;
use crate::model::item::ItemId;
use crate::model::page::{Details, NO_BROWSER, WebDetails};
use crate::model::shelf::{Part, Reading};
use crowbar_actions::apps::{self, AppsStartArgs};
use crowbar_actions::error::ActionError;
use crowbar_actions::job::JobRequest;
use crowbar_actions::network::{WayOutWatcher, has_a_way_out};
use crowbar_actions::vendor_apps::recipe::{AppKind, check_name};
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppsPort, VendorAppsShowArgs};
use crowbar_actions::watch::WatchHandle;
use crowbar_vendor_apps::{Engine, InUse, LookedUp};
use std::path::Path;
use std::sync::Arc;
use website::{Awaited, Hears};

/// An answer, or why there is none in words for the person.
pub type Said<T> = Result<T, String>;

/// Tells the window that a part changed. It answers false once the window is
/// gone.
pub type Tell = Arc<dyn Fn(Part) -> bool + Send + Sync>;

/// Every call may take a while, so none is made on the thread that draws but
/// [`Machine::read`] of [`Part::Catalog`].
pub trait Machine: Send + Sync {
    fn read(&self, part: Part) -> Reading;

    /// Calls `tell` for each part that changes, for as long as the answer is
    /// kept.
    fn watch(&self, tell: Tell) -> Watching;

    /// What a page says of an app or a package. With `release` its latest
    /// release is looked up too, which reads the network.
    fn show(&self, id: &ItemId, release: bool) -> Said<Details>;

    /// What of an installed app runs now and what the Trash waits for, or
    /// `None` when that cannot be told.
    fn in_use(&self, app: &str) -> Option<InUse>;

    /// What brought the launcher entry of this ID, or `None` for one that no
    /// app and no package did. Whether that can be removed, the question says.
    fn owner_of(&self, entry: &str) -> Said<Option<ItemId>>;

    /// Begins a job, which goes on when the window closes, and answers its ID.
    fn start(&self, request: &JobRequest) -> Said<String>;

    fn cancel(&self, job: &str) -> Said<()>;

    /// Notes that the person has moved on from a job's result.
    fn seen(&self, job: &str) -> Said<()>;

    /// Starts the app that has the launcher entry of this ID.
    fn open(&self, entry: &str) -> Said<()>;

    /// Moves the person's own recipe of an app to the Trash.
    fn discard(&self, app: &str) -> Said<()>;

    /// Looks up what the person typed as a website's address, for as long as
    /// the answer is kept. It answers at once and tells what it finds, more
    /// than once for a new website.
    fn look_up_site(&self, typed: &str, tell: Hears<Said<LookedUp>>) -> Awaited;

    /// Draws the file the person chose as a website's icon and tells the PNG.
    /// It answers at once. An SVG can take long to draw, which goes on for as
    /// long as the answer is kept.
    fn draw_icon(&self, file: &Path, tell: Hears<Said<Vec<u8>>>) -> Awaited;

    /// Whether the step that an installed app leaves to the person is done. It
    /// asks the app.
    fn is_step_done(&self, app: &str) -> Said<bool>;

    /// Begins that step and opens the page it goes on at in the person's
    /// browser. True for one that is done already, which opens nothing.
    fn begin_step(&self, app: &str) -> Said<bool>;
}

/// The watches [`Machine::watch`] began. They end with it.
#[derive(Default)]
pub struct Watching {
    _watches: Vec<WatchHandle>,
}

pub struct ThisMachine;

fn in_words(error: &ActionError, instead: &str) -> String {
    let words = said(&error.message, instead);
    if words != error.message {
        eprintln!("crowbaros-software: {error}");
    }
    words
}

fn cannot_look_up(error: ActionError) -> String {
    in_words(&error, "It can't be looked up right now.")
}

fn without_addresses(mut app: VendorAppDetails) -> VendorAppDetails {
    let hidden = |why: String, instead: &str| in_words(&ActionError::unavailable(why), instead);
    for why in [&app.trash_error, &app.removes_packages_error].into_iter().flatten() {
        eprintln!("crowbaros-software: {why}");
    }
    app.latest_error = app
        .latest_error
        .map(|why| hidden(why, "Its latest release can't be looked up right now."));
    app.recipe_error = app.recipe_error.map(|why| hidden(why, "Its recipe is refused."));
    app
}

fn app_of_entry(entry: &str, folder: Option<&Path>, is_installed: &dyn Fn(&str) -> bool) -> Option<ItemId> {
    let app = entry.strip_suffix(".desktop")?;
    let is_its_own = check_name(app).is_ok() && folder?.join(entry).is_file() && is_installed(app);
    is_its_own.then(|| ItemId::App(app.into()))
}

fn watch_all(tell: &Tell) -> Vec<Result<WatchHandle, ActionError>> {
    let (of_apps, of_packages, of_network) = (tell.clone(), tell.clone(), tell.clone());
    let mut watches = vec![
        crowbar_vendor_apps::watch_catalog(move || of_apps(Part::Catalog) && of_apps(Part::Installed)),
        packages::watch(move || of_packages(Part::Packages) && of_packages(Part::Catalog)),
        WayOutWatcher::spawn(move |_| of_network(Part::Network)),
    ];
    match jobs::watch(tell) {
        Ok(of_jobs) => watches.extend(of_jobs.map(Ok)),
        Err(error) => watches.push(Err(error)),
    }
    watches
}

impl Machine for ThisMachine {
    fn read(&self, part: Part) -> Reading {
        match part {
            Part::Catalog => catalog::read(),
            Part::Installed => Reading::Installed(catalog::installed().into()),
            Part::Packages => Reading::Packages(packages::installed().into()),
            Part::Void => Reading::Void(packages::all_of_void().into()),
            Part::Updates => Reading::Updates(jobs::ready()),
            Part::Job => jobs::read(),
            Part::Network => Reading::Network {
                online: has_a_way_out(),
            },
        }
    }

    fn watch(&self, tell: Tell) -> Watching {
        let watches = watch_all(&tell)
            .into_iter()
            .filter_map(|watch| watch.inspect_err(|error| eprintln!("crowbaros-software: {error}")).ok());
        Watching {
            _watches: watches.collect(),
        }
    }

    fn show(&self, id: &ItemId, release: bool) -> Said<Details> {
        match id {
            ItemId::App(name) => {
                let args = VendorAppsShowArgs {
                    name: name.clone(),
                    release,
                };
                let app = without_addresses(Engine.show(&args).map_err(cannot_look_up)?);
                Ok(match app.kind {
                    AppKind::Download | AppKind::Void => Details::App(Box::new(app)),
                    AppKind::Web => Details::Web(Box::new(WebDetails {
                        browser: apps::web_app_browser().unwrap_or_else(|error| {
                            eprintln!("crowbaros-software: {error}");
                            Some("your browser".into())
                        }),
                        app,
                    })),
                })
            }
            ItemId::Package(name) => packages::show(name, release).map(|package| Details::Package(Box::new(package))),
            ItemId::Website(_) => Err("Its app isn't there yet.".into()),
        }
    }

    fn in_use(&self, app: &str) -> Option<InUse> {
        crowbar_vendor_apps::in_use(app).ok()
    }

    fn owner_of(&self, entry: &str) -> Said<Option<ItemId>> {
        let folder = apps::personal_application_dir();
        match app_of_entry(entry, folder.as_deref(), &|app| Engine.is_installed(app)) {
            Some(app) => Ok(Some(app)),
            None => packages::owner_of_entry(entry),
        }
    }

    fn start(&self, request: &JobRequest) -> Said<String> {
        jobs::start(request)
    }

    fn cancel(&self, job: &str) -> Said<()> {
        jobs::cancel(job)
    }

    fn seen(&self, job: &str) -> Said<()> {
        jobs::seen(job)
    }

    fn open(&self, entry: &str) -> Said<()> {
        if catalog::is_a_web_app(entry, &catalog::read()) && matches!(apps::web_app_browser(), Ok(None)) {
            return Err(NO_BROWSER.into());
        }
        let args = AppsStartArgs {
            id: entry.into(),
            files: Vec::new(),
            link: None,
            start_for: None,
        };
        let opened = apps::start(&args).map(drop);
        opened.map_err(|error| in_words(&error, "It couldn't be opened."))
    }

    fn discard(&self, app: &str) -> Said<()> {
        let discarded = Engine.discard(app).map(drop);
        discarded.map_err(|error| in_words(&error, "Its recipe couldn't be discarded."))
    }

    fn look_up_site(&self, typed: &str, tell: Hears<Said<LookedUp>>) -> Awaited {
        website::look_up(typed, tell)
    }

    fn draw_icon(&self, file: &Path, tell: Hears<Said<Vec<u8>>>) -> Awaited {
        website::draw_icon(file, tell)
    }

    fn is_step_done(&self, app: &str) -> Said<bool> {
        step::is_done(app)
    }

    fn begin_step(&self, app: &str) -> Said<bool> {
        step::begin(app)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_launcher_entry_is_an_app_s_only_where_the_person_has_one_of_that_name() {
        let folder = tempfile::tempdir().unwrap();
        let entry = "signal-desktop.desktop";
        let owner = |entry: &str, installed: bool| app_of_entry(entry, Some(folder.path()), &|_| installed);
        assert_eq!(owner(entry, true), None, "the system's entry is a package's");
        std::fs::write(folder.path().join(entry), "[Desktop Entry]\n").unwrap();
        assert_eq!(owner(entry, true), Some(ItemId::App("signal-desktop".into())));
        assert_eq!(owner(entry, false), None);
        assert_eq!(owner("another.desktop", true), None);
        assert_eq!(app_of_entry(entry, None, &|_| true), None);
    }
}
