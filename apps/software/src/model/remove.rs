// SPDX-License-Identifier: MIT

use super::act::Act;
use super::facts::{as_told, stays, what_it_has};
use super::item::{AppItem, From, ItemId, Mine, State};
use super::job::why_it_stays;
use super::page::{Details, busy};
use super::shelf::{Loaded, Shelf};
use super::system::READING;
use crowbar_actions::snapshots::RESTORE_WAITS;
use crowbar_actions::software::updates::listed;
use crowbar_actions::text::size;
use crowbar_actions::vendor_apps::{VendorAppDetails, VendorAppKeeps, VendorAppProcess};
use std::path::Path;

/// The question before an app or a package is removed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RemoveQuestion {
    /// `Remove Google Chrome?`, and for a Void package always the package:
    /// `Remove nvidia?`
    pub title: String,
    /// What goes with a web app and what stays, in place of an offer.
    pub says: Option<&'static str>,
    /// The offer to move what it saved to the Trash.
    pub offer: Option<TrashOffer>,
    /// The apps that go with a package, what stays, what goes too, and where the
    /// person's own work is, one sentence each.
    pub notes: Vec<String>,
    /// What **Remove** does.
    pub act: Act,
    /// Why **Remove** cannot be used now.
    pub blocked: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrashOffer {
    pub is_ticked: bool,
    /// `1.8 GB, including bookmarks and history`, or `Measuring…`.
    pub words: String,
    /// Each folder it would move, with its size where there is more than one.
    pub folders: Vec<(String, Option<String>)>,
}

pub const OFFER: &str = "Also move its settings and data to the Trash";
pub const LEAVE_IT: &str = "Leave it unticked to pick up where you left off if you install it again.";

const WEB_GOES: &str = "Its window and launcher entry go. Your browser keeps the site's data and sign-in.";
const RECIPE_GOES: &str = "Your own recipe for it goes too.";
const STILL_MEASURING: &str = "What would go to the Trash is still being measured.";
const STAYS_AT_HOME: &str = "Its own settings stay in your home folder.";
const PACKAGES_STAY: &str = "Any Void packages installed for it stay. It isn't known what else needs them.";

const NEEDS_ARE_UNKNOWN: &str = "It isn't known what else needs it, so it can't be removed right now.";

/// The question about `item`. **Remove** is blocked for what is not there and
/// for what CrowbarOS or anything else needs, whatever link led here.
pub fn question(item: &AppItem, details: &Loaded<Details>, trash: bool, shelf: &Shelf) -> RemoveQuestion {
    let item = &as_told(item, details.ready());
    let mut is_unknown = false;
    let mut offer = None;
    let mut notes = Vec::new();
    let mut says = None;
    notes.extend(what_it_has(item, details.ready(), shelf));
    match details {
        _ if item.is_web() => {
            says = Some(WEB_GOES);
            notes.extend((item.mine != Mine::No).then(|| RECIPE_GOES.into()));
        }
        Loaded::Loading | Loaded::Ready(Details::Package(_)) if matches!(item.id, ItemId::Package(_)) => {
            notes.push(STAYS_AT_HOME.into());
        }
        Loaded::Loading | Loaded::Ready(Details::Package(_) | Details::Web(_)) => {
            offer = Some(TrashOffer {
                is_ticked: trash,
                words: "Measuring…".into(),
                folders: Vec::new(),
            });
        }
        Loaded::Failed(why) => notes.push(why.clone()),
        Loaded::Ready(Details::App(app)) => {
            let (own, shared): (Vec<_>, Vec<_>) = app
                .keeps
                .iter()
                .filter(|kept| kept.bytes.is_some() && !app.work.iter().any(|work| meet(&kept.path, work)))
                .partition(|kept| kept.used_by.is_empty());
            let of_void = app.setup.as_ref();
            let left = of_void.and_then(|setup| setup.stays.clone());
            match &app.trash_error {
                Some(error) => notes.push(why_it_stays(error).into()),
                None if own.is_empty() && left.is_some() => {}
                None if own.is_empty() => notes.push(STAYS_AT_HOME.into()),
                None => offer = Some(trash_offer(&own, app.holds.as_deref(), trash)),
            }
            for kept in shared {
                let others: Vec<String> = kept.used_by.iter().map(|name| named(name, shelf)).collect();
                let others: Vec<&str> = others.iter().map(String::as_str).collect();
                notes.push(format!(
                    "~/{} stays: {} {} it too.",
                    kept.path,
                    listed(&others),
                    if others.len() == 1 { "uses" } else { "use" }
                ));
            }
            if !app.work.is_empty() {
                let places: Vec<String> = app.work.iter().map(|path| format!("~/{path}")).collect();
                notes.push(format!("Your own work stays in {}.", places.join(", ")));
            }
            notes.extend(left);
            if let Some(setup) = of_void {
                notes.extend(goes("Turns off its service", &setup.turns_off));
                notes.extend(goes("Removes the Void package", &app.removes_packages));
                notes.extend(stay_behind(item, &app.removes_packages, shelf));
                is_unknown = app.removes_packages_error.is_some();
            } else {
                if !app.removes_packages.is_empty() {
                    notes.push(format!("Also removes {}.", app.removes_packages.join(", ")));
                }
                if app.removes_packages_error.is_some() {
                    notes.push(PACKAGES_STAY.into());
                }
            }
        }
    }
    let blocked = match (item.state, &shelf.packages) {
        (State::NotInstalled, _) => Some("It isn't installed.".into()),
        (State::NotKnown, Loaded::Failed(why)) => Some(why.clone()),
        (State::NotKnown, _) => Some(READING.into()),
        _ if is_unknown => Some(NEEDS_ARE_UNKNOWN.into()),
        (State::Installed | State::UpdateReady | State::FilesMissing, _) => {
            stays(&item.needed_by).map(|why| format!("{why}."))
        }
    };
    if blocked.is_some() {
        offer = None;
        says = None;
        notes.clear();
    }
    let ticked = offer.as_ref().is_some_and(|offer| offer.is_ticked);
    let still_runs = match details {
        Loaded::Ready(Details::App(app)) if ticked && !app.trash_waits_for.is_empty() => {
            Some(close_first(app, &item.label()))
        }
        _ => None,
    };
    let is_measuring = offer
        .as_ref()
        .filter(|offer| offer.is_ticked && offer.folders.is_empty())
        .map(|_| STILL_MEASURING.into());
    RemoveQuestion {
        title: format!("Remove {}?", item.label()),
        act: Act::Remove {
            id: item.id.clone(),
            trash: trash && offer.is_some(),
        },
        says,
        offer,
        notes,
        blocked: blocked
            .or_else(|| busy(shelf))
            .or_else(|| waits_for_the_restart(item, details, shelf).map(str::to_owned))
            .or(still_runs)
            .or(is_measuring),
    }
}

fn waits_for_the_restart(item: &AppItem, details: &Loaded<Details>, shelf: &Shelf) -> Option<&'static str> {
    if !shelf.goes_back || item.is_web() {
        return None;
    }
    let changes_the_system = match details {
        _ if item.from == From::Void => true,
        Loaded::Loading => return Some(READING),
        Loaded::Ready(Details::App(app)) => {
            let has_files_of_root = app
                .system
                .as_ref()
                .is_some_and(|system| system.in_place.is_some() || system.changing);
            has_files_of_root || !(app.removes_packages.is_empty() && app.root_remove.is_empty())
        }
        Loaded::Ready(Details::Web(_) | Details::Package(_)) | Loaded::Failed(_) => false,
    };
    changes_the_system.then_some(RESTORE_WAITS)
}

/// Why the question about `was` has to be left now that the shelf has `now` in
/// its place, or nothing. `None` while it is about the same thing, and for what
/// could not be removed before either.
pub fn no_longer_about(was: &AppItem, now: Option<&AppItem>) -> Option<String> {
    let kind = |item: &AppItem| (item.is_web(), item.from == From::Void);
    let was_called = was.label();
    if let Some(now) = now.filter(|now| now.id != was.id) {
        return Some(format!("{was_called} is part of {} now.", now.label()));
    }
    let Some(now) = now.filter(|now| now.state != State::NotInstalled) else {
        return was
            .can_be_removed()
            .then(|| format!("{was_called} isn't installed any more."));
    };
    (was.can_be_removed() && kind(was) != kind(now))
        .then(|| format!("{was_called} is another app of that name now. Look at it before you remove it."))
}

fn stay_behind(item: &AppItem, going: &[String], shelf: &Shelf) -> Option<String> {
    let is_there = |name: &str| !going.is_empty() && shelf.package(name).is_some();
    let stays = |name: &&str| is_there(name) && !going.iter().any(|goes| goes == name);
    let names: Vec<&str> = item.packages.iter().map(String::as_str).filter(stays).collect();
    match &names[..] {
        [] => None,
        [only] => Some(format!(
            "{only} stays. It was there before, or something else needs it."
        )),
        several => Some(format!(
            "{} stay. They were there before, or something else needs them.",
            listed(several)
        )),
    }
}

fn goes(one: &str, names: &[String]) -> Option<String> {
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    match &names[..] {
        [] => None,
        [only] => Some(format!("{one} {only}.")),
        several => Some(format!("{one}s {}.", listed(several))),
    }
}

fn close_first(app: &VendorAppDetails, label: &str) -> String {
    let is_its_own = |held: &VendorAppProcess| app.running.iter().any(|own| own.pid == held.pid);
    if app.trash_waits_for.iter().any(is_its_own) {
        return format!("Close {label} first.");
    }
    let mut others: Vec<&str> = Vec::new();
    for held in &app.trash_waits_for {
        let program = program(&held.command);
        if !others.contains(&program) {
            others.push(program);
        }
    }
    format!(
        "Close {} first, so nothing writes to the folders of {label}.",
        listed(&others)
    )
}

fn program(command: &str) -> &str {
    let started = command.split(' ').next().unwrap_or(command);
    let name = started.rsplit('/').next().unwrap_or(started);
    name.trim_start_matches('-').trim_end_matches(':')
}

fn named(app: &str, shelf: &Shelf) -> String {
    let known = shelf.item(&ItemId::App(app.into()));
    known.map_or_else(|| app.into(), |app| app.label())
}

fn meet(one: &str, other: &str) -> bool {
    let (one, other) = (Path::new(one), Path::new(other));
    one.starts_with(other) || other.starts_with(one)
}

fn trash_offer(own: &[&VendorAppKeeps], holds: Option<&str>, is_ticked: bool) -> TrashOffer {
    let whole = own.iter().filter_map(|kept| kept.bytes).fold(0, u64::saturating_add);
    TrashOffer {
        is_ticked,
        words: match holds {
            Some(holds) => format!("{}, including {holds}", size(whole)),
            None => format!("{}. Everything it saved in your home folder", size(whole)),
        },
        folders: own
            .iter()
            .map(|kept| {
                let bytes = kept.bytes.filter(|_| own.len() > 1);
                (format!("~/{}", kept.path), bytes.map(size))
            })
            .collect(),
    }
}
