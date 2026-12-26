// SPDX-License-Identifier: MIT
//! What an installed app still needs before it is ready: the rest of its setup,
//! and the step that only the person can take, such as signing in.

use super::item::{AppItem, From};
use crowbar_actions::job::NextStep;
use crowbar_actions::software::updates::listed;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppSetup};

/// How far the person's own step of an installed app is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The app is asked whether it is done, for the first time.
    NotKnown,
    Left,
    /// The app is asked for the page the step goes on at.
    Beginning,
    /// That page is open in the person's browser.
    InTheBrowser,
    Done,
}

/// What is said once the person's own step is done.
pub const READY: &str = "That's done. It is ready to use.";
/// Why the step did not begin where the rest of the setup comes first.
pub const SET_UP_FIRST: &str = "Its setup has to be finished first.";

/// What an installed app still needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Left {
    Nothing,
    /// The rest of its setup. `why` says which part, in a sentence.
    Setup {
        why: String,
        needs_network: bool,
    },
    /// Its own step, once it is known whether that is done.
    NotKnown,
    /// Its own step, which is one of the others in [`Step`].
    Next {
        next: NextStep,
        step: Step,
        has_a_service: bool,
    },
}

pub(super) fn left(item: &AppItem, app: Option<&VendorAppDetails>, step: Option<Step>) -> Left {
    let Some(app) = app.filter(|app| app.installed && item.is_installed()) else {
        return Left::Nothing;
    };
    if let Some(setup) = app.setup.as_ref().filter(|setup| setup.unfinished) {
        if item.has_no_recipe() {
            return Left::Nothing;
        }
        return Left::Setup {
            why: why(setup, &app.missing_packages),
            needs_network: !app.missing_packages.is_empty(),
        };
    }
    match (&app.next, step) {
        (None, _) | (Some(_), Some(Step::Done)) => Left::Nothing,
        (Some(_), None | Some(Step::NotKnown)) => Left::NotKnown,
        (Some(next), Some(step)) => Left::Next {
            next: next.clone(),
            step,
            has_a_service: app.setup.as_ref().is_some_and(|setup| !setup.services.is_empty()),
        },
    }
}

fn why(setup: &VendorAppSetup, missing: &[String]) -> String {
    let missing: Vec<&str> = missing.iter().map(String::as_str).collect();
    match (setup.services_off.len(), &missing[..]) {
        (0, []) => "A setup step didn't finish, or no longer holds.".into(),
        (0, missing) => format!("It needs {} too.", listed(missing)),
        (1, _) => "Its service is off.".into(),
        _ => "Its services are off.".into(),
    }
}

/// What an install turns on, for the facts of an app.
pub(super) fn turns_on(app: &VendorAppDetails) -> Option<String> {
    let setup = app
        .setup
        .as_ref()
        .filter(|setup| setup.services_off.is_empty() || !app.installed)?;
    let services: Vec<&str> = setup.services.iter().map(String::as_str).collect();
    match &services[..] {
        [] => None,
        [service] => Some(format!("Turns on the {service} service, so it runs from startup")),
        several => Some(format!(
            "Turns on the {} services, so they run from startup",
            listed(several)
        )),
    }
}

/// What the yes to the install of a Void app is for, or `None` where there is
/// nothing to set up.
pub(super) fn needs(app: &VendorAppDetails) -> Option<&'static str> {
    let setup = app.setup.as_ref()?;
    match setup.services.len() {
        0 if app.root_install.is_empty() => None,
        0 => Some("Your yes once, to install it and set it up"),
        1 => Some("Your yes once, for the install and the service together"),
        _ => Some("Your yes once, for the install and the services together"),
    }
}

/// `version` without the number of Void's own revision, for an app of Void's.
pub fn of_the_app<'a>(from: &From, version: &'a str) -> &'a str {
    match (from, version.rsplit_once('_')) {
        (From::Void, Some((version, _))) => version,
        _ => version,
    }
}
