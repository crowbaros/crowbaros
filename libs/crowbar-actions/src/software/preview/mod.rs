// SPDX-License-Identifier: MIT
//! The preview of a package transaction: the dry runs XBPS is asked for, and
//! the readers of the rows they print.
//!
//! Only [`pending_updates`] and [`pending_install`] run a process or read a
//! file.
//!
//! While [`XBPS_PACKAGE`] itself has an update, XBPS lists that update and
//! what is tied to it, and holds every other one back. What it holds back is
//! asked for in a second dry run, in an [`UpdateRoot`]: a folder whose
//! package database says what the system's own will say once that first
//! update is made. [`join_update_dry_runs`] puts the two together.

mod pending;
#[cfg(test)]
mod tests;

pub use crate::pending_package::PendingPackage;
pub(super) use pending::refuse_a_change;
pub use pending::{pending_install, pending_updates, plan_install};

use super::xbps::split_package_identifier;
use super::{DEFAULT_XBPS_QUERY, is_valid_xbps_package_name};
use crate::error::ActionError;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

/// Void's program that installs and updates packages.
pub const XBPS_INSTALL: &str = "/usr/bin/xbps-install";

/// The name of [`XBPS_INSTALL`], as a person types it at a terminal.
pub const XBPS_INSTALL_NAME: &str = "xbps-install";

/// XBPS's database of the installed packages, a property list in XML.
pub const PACKAGE_DATABASE: &str = "/var/db/xbps/pkgdb-0.38.plist";

/// The package XBPS comes in. While it has an update, XBPS changes nothing
/// else ([`holds_updates_back`]).
const XBPS_PACKAGE: &str = "xbps";

/// The folders XBPS reads its settings, its repositories, and the
/// repositories' keys from, under the root it works on.
const XBPS_SETTINGS_FOLDERS: [&str; 3] = ["/etc/xbps.d", "/usr/share/xbps.d", "/var/db/xbps/keys"];

/// The lists in a package's entry, in a repository and in the package
/// database alike, that XBPS resolves a transaction by.
const PACKAGE_LISTS: [&str; 7] = [
    "conflicts",
    "provides",
    "replaces",
    "reverts",
    "run_depends",
    "shlib-provides",
    "shlib-requires",
];

fn split_row_identifier(id: &str) -> Result<(&str, &str), ActionError> {
    split_package_identifier(id, is_valid_xbps_package_name)
        .ok_or_else(|| ActionError::corrupt_state(format!("Invalid XBPS package identifier: {id}")))
}

fn update_everything() -> (&'static str, Vec<&'static str>) {
    (XBPS_INSTALL, vec!["-M", "-u", "-n"])
}

/// A folder in which XBPS resolves the rest of an update without touching
/// the system.
///
/// It needs [`PACKAGE_DATABASE`] and [`XBPS_SETTINGS_FOLDERS`]. XBPS refuses
/// an update larger than the space left where the root is, so it belongs on
/// the system's own disk. [`fetch_indexes`](Self::fetch_indexes) runs first:
/// the other two read what it fetched.
#[derive(Clone, Copy, Debug)]
struct UpdateRoot<'a>(&'a str);

impl<'a> UpdateRoot<'a> {
    /// Fetches the repository indexes into the root.
    fn fetch_indexes(self) -> (&'static str, Vec<&'a str>) {
        (XBPS_INSTALL, vec!["-S", "-r", self.0])
    }

    /// Shows the package `id` as its repository has it, for
    /// [`parse_package_lists`].
    fn show(self, id: &'a str) -> (&'static str, Vec<&'a str>) {
        (DEFAULT_XBPS_QUERY, vec!["-r", self.0, "-R", "-S", "--", id])
    }

    /// The dry run of updating every package in the root's database.
    fn updates(self) -> (&'static str, Vec<&'a str>) {
        (XBPS_INSTALL, vec!["-u", "-n", "-r", self.0])
    }
}

/// The [`PACKAGE_LISTS`] in what [`UpdateRoot::show`] printed.
fn parse_package_lists(shown: &str) -> BTreeMap<&'static str, Vec<&str>> {
    let mut lists = BTreeMap::<_, Vec<_>>::new();
    let mut within = None;
    for line in shown.lines() {
        match (line.strip_prefix('\t'), within) {
            (Some(item), Some(list)) => lists.entry(list).or_default().push(item),
            (Some(_), None) => (),
            (None, _) => {
                within = PACKAGE_LISTS
                    .into_iter()
                    .find(|list| line.strip_suffix(':') == Some(*list));
            }
        }
    }
    lists
}

fn row_change(row: &str) -> Option<(&str, &str, &str)> {
    let mut columns = row.split_whitespace();
    let id = columns.next()?;
    let (name, _) = split_row_identifier(id).ok()?;
    Some((name, id, columns.next()?))
}

fn row_package_and_action(row: &str) -> Option<(&str, &str)> {
    row_change(row).map(|(name, _, action)| (name, action))
}

/// Each package a dry run's rows change, by name, with the identifier it has
/// afterwards, or `None` once it is removed.
fn changed_packages(rows: &str) -> BTreeMap<&str, Option<&str>> {
    rows.lines()
        .filter_map(row_change)
        .filter_map(|(name, id, action)| match action {
            "remove" => Some((name, None)),
            "hold" | "configure" => None,
            _ => Some((name, Some(id))),
        })
        .collect()
}

/// Whether the rows of [`update_everything`] are only the update of
/// [`XBPS_PACKAGE`] and what is tied to it, with every other update held
/// back until that one is made.
///
/// It is an error when [`XBPS_PACKAGE`] is on hold, since XBPS then refuses
/// every other update until the person releases it.
fn holds_updates_back(updates: &str) -> Result<bool, ActionError> {
    match updates
        .lines()
        .filter_map(row_package_and_action)
        .find(|(name, _)| *name == XBPS_PACKAGE)
    {
        Some((_, "hold")) => Err(ActionError::unavailable(
            "XBPS is on hold and has an update, so nothing else can be updated. Release it with `sudo xbps-pkgdb -m unhold xbps`, then try again.",
        )),
        found => Ok(found.is_some()),
    }
}

pub(super) fn holds_the_rest_back(pending: &[PendingPackage]) -> bool {
    pending
        .iter()
        .any(|package| package.name == XBPS_PACKAGE && package.to.is_some())
}

/// The rows of a whole update: those of `xbps_first`, the update of
/// [`XBPS_PACKAGE`], then those of `rest`, the dry run once that is made.
///
/// A package in both has one row. It keeps its first, unless the rest removes
/// it. One the first removes and the rest installs is an update. One the
/// first installs and the rest removes has no row, since the update leaves it
/// as absent as it was.
fn join_update_dry_runs(xbps_first: &str, rest: &str) -> String {
    let actions = |text| -> HashMap<_, _> { str::lines(text).filter_map(row_package_and_action).collect() };
    let (first_actions, rest_actions) = (actions(xbps_first), actions(rest));
    let first_stays = |row: &&str| {
        row_package_and_action(row).is_none_or(|(name, first)| match rest_actions.get(name) {
            Some(&"remove") => first == "remove",
            Some(&"install") => first != "remove",
            _ => true,
        })
    };
    let rest_stays = |row| {
        let Some((name, action)) = row_package_and_action(row) else {
            return Some(Cow::Borrowed(row));
        };
        match (first_actions.get(name).copied(), action) {
            (None, _) => Some(Cow::Borrowed(row)),
            (Some("remove"), "install") => Some(Cow::Owned(row.replacen(" install ", " update ", 1))),
            (Some("remove" | "install"), _) => None,
            (Some(_), "remove") => Some(Cow::Borrowed(row)),
            (Some(_), _) => None,
        }
    };
    let kept_first = xbps_first.lines().filter(first_stays).map(Cow::Borrowed);
    kept_first
        .chain(rest.lines().filter_map(rest_stays))
        .collect::<Vec<_>>()
        .join("\n")
}
