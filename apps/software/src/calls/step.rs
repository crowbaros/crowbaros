// SPDX-License-Identifier: MIT
//! The step that an installed app leaves to the person, such as signing in.

use super::Said;
use crowbar_actions::apps::{self, AppsStartArgs, FolderApps, current_locale};
use crowbar_actions::error::{ActionError, ErrorKind};
use crowbar_actions::vendor_apps::{VendorAppNextResult, VendorAppsNextArgs, VendorAppsPort};
use crowbar_vendor_apps::Engine;

fn next(app: &str, begin: bool) -> Result<VendorAppNextResult, ActionError> {
    Engine.next(&VendorAppsNextArgs {
        name: app.into(),
        begin,
    })
}

fn log(what: &str, error: &ActionError) {
    eprintln!("crowbaros-software: {what}: {error}");
}

pub(super) fn is_done(app: &str) -> Said<bool> {
    let asked = next(app, false).map(|answer| answer.done);
    asked.map_err(|error| {
        log("whether the next step is done is not known", &error);
        format!("{} doesn't say how far it is.", Engine.label(app))
    })
}

pub(super) fn begin(app: &str) -> Said<bool> {
    let answer = next(app, true).map_err(|error| {
        log("the next step could not begin", &error);
        let label = Engine.label(app);
        match error.kind {
            ErrorKind::Conflict => format!("{label} has to be set up first."),
            _ => format!("{label} gave no page to go on at. Try again in a while."),
        }
    })?;
    if let Some(link) = answer.link {
        open(&link).map_err(|error| {
            log("the page of the next step could not be opened", &error);
            "Your browser couldn't be started.".to_owned()
        })?;
    }
    Ok(answer.done)
}

fn open(link: &str) -> Result<(), ActionError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    let browser = FolderApps::for_user()?.browser(&path, &current_locale());
    let browser = browser.map_err(ActionError::unavailable)?;
    let args = AppsStartArgs {
        id: browser.id,
        files: Vec::new(),
        link: Some(link.into()),
        start_for: None,
    };
    apps::start(&args).map(drop)
}
