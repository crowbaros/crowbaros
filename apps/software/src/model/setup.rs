// SPDX-License-Identifier: MIT
//! What an installed app still needs before it is ready: the rest of its setup,
//! and the step that only the person can take, such as signing in.

use super::item::{AppItem, From};
use super::shelf::Shelf;
use super::step::Step;
use crowbar_actions::job::NextStep;
use crowbar_actions::software::updates::listed;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppSetup};

/// What is said once the app says that the person's own step is done. That is
/// all it says: a sign-in can still wait for somebody else.
pub const STEP_IS_DONE: &str = "That step is done.";
/// Why the step did not begin where the rest of the setup comes first.
pub const SET_UP_FIRST: &str = "Its setup has to be finished first.";

const DOES_NOT_HOLD: &str = "A setup step didn't finish, or no longer holds.";

/// What an installed app still needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Left {
    Nothing,
    /// It is not known yet, so nothing is the first thing to do.
    NotKnown,
    /// The rest of its setup. `why` says which part, in a sentence.
    Setup {
        why: String,
        needs_network: bool,
    },
    /// Its own step, which is `Left`, `Beginning` or `InTheBrowser`.
    Next {
        next: NextStep,
        step: Step,
        has_a_service: bool,
    },
}

/// What `item` needs now. The details of its page say which part of its setup
/// is not done, and where they say that the app is gone nothing is left. Without
/// them the lists say whether any part is.
pub(super) fn left(item: &AppItem, told: Option<&VendorAppDetails>, shelf: &Shelf) -> Left {
    let is_at_work = shelf.under_way().is_some_and(|job| job.item == item.id);
    if is_at_work || !item.is_installed() {
        return Left::Nothing;
    }
    let has_gone = told.is_some_and(|app| !app.installed);
    let setup = told.and_then(|app| app.setup.as_ref());
    let is_unfinished = match told {
        Some(_) => Some(!has_gone && setup.is_some_and(|setup| setup.unfinished)),
        None => shelf.has_setup_left(item),
    };
    if is_unfinished == Some(true) {
        if item.has_no_recipe() {
            return Left::Nothing;
        }
        let missing = told.map_or_else(|| shelf.missing_packages(item), |app| app.missing_packages.clone());
        return Left::Setup {
            why: why(setup, &missing),
            needs_network: !missing.is_empty(),
        };
    }
    match (&item.next, shelf.step(&item.id)) {
        _ if is_unfinished.is_none() => Left::NotKnown,
        (None, _) | (Some(_), Some(Step::Done)) => Left::Nothing,
        (Some(_), None | Some(Step::NotKnown)) => Left::NotKnown,
        _ if has_gone => Left::Nothing,
        (Some(next), Some(step)) => Left::Next {
            next: next.clone(),
            step,
            has_a_service: setup.is_some_and(|setup| !setup.services.is_empty()),
        },
    }
}

fn why(setup: Option<&VendorAppSetup>, missing: &[String]) -> String {
    let names = |names: &[String]| listed(&names.iter().map(String::as_str).collect::<Vec<_>>());
    let off = setup.map_or(&[][..], |setup| &setup.services_off);
    let are_all_off = setup.is_some_and(|setup| off.len() >= setup.services.len());
    match (off, missing) {
        ([], []) => DOES_NOT_HOLD.into(),
        ([], missing) => format!("It needs {} too.", names(missing)),
        ([_], _) if are_all_off => "Its service is off.".into(),
        ([only], _) => format!("Its {only} service is off."),
        _ if are_all_off => "Its services are off.".into(),
        (several, _) => format!("Its {} services are off.", names(several)),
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
