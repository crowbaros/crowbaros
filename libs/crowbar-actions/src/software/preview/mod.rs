// SPDX-License-Identifier: MIT
//! The preview of a package transaction: the dry runs XBPS is asked for, and
//! the reader of the rows they print.
//!
//! Only [`pending_updates`] and [`pending_install`] run a process or read a file. [`DryRun::command`] gives
//! the program and its arguments to the caller that runs it, and
//! [`summarize_dry_run`] reads what the program printed. The sizes of what
//! is installed come from XBPS's package database at [`PACKAGE_DATABASE`],
//! which is XML: the caller reads it, so that this library links no XML
//! reader.
//!
//! While [`XBPS_PACKAGE`] itself has an update, XBPS lists that update and
//! what is tied to it, and holds every other one back. What it holds back is
//! asked for in a second dry run, in an [`UpdateRoot`]: a folder whose
//! package database says what the system's own will say once that first
//! update is made. [`join_update_dry_runs`] puts the two together.

mod pending;
#[cfg(test)]
mod tests;

pub(super) use pending::pending_install;
pub use pending::{PendingPackage, pending_updates};

use super::DEFAULT_XBPS_QUERY;
use super::xbps::split_package_identifier;
use crate::error::ActionError;
use std::borrow::Cow;
use std::collections::{BTreeMap, HashMap};

/// Void's program that installs and updates packages.
pub const XBPS_INSTALL: &str = "/usr/bin/xbps-install";

/// The name of [`XBPS_INSTALL`], as a person types it at a terminal.
pub const XBPS_INSTALL_NAME: &str = "xbps-install";

/// Void's program that removes packages.
pub const XBPS_REMOVE: &str = "/usr/bin/xbps-remove";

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

/// The preview's rule for a package name: it starts with an ASCII letter or
/// digit and holds only ASCII letters, digits, and `._+-`, so it cannot be
/// read as an option.
///
/// It sets no limit on the name's length, where the rule the root helper
/// holds a name to
/// ([`is_valid_xbps_package_name`](crowbar_ipc::root_helper::is_valid_xbps_package_name))
/// stops at 128 bytes.
pub fn is_valid_preview_package_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"._+-".contains(&b))
}

/// The name and the version of an identifier a dry run or the package
/// database gives, split at its last hyphen, when the name passes
/// [`is_valid_preview_package_name`].
pub fn split_preview_package_identifier(id: &str) -> Result<(&str, &str), ActionError> {
    split_package_identifier(id, is_valid_preview_package_name)
        .ok_or_else(|| ActionError::corrupt_state(format!("Invalid XBPS package identifier: {id}")))
}

/// A transaction XBPS is asked to describe without carrying it out.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DryRun<'a> {
    /// Installing the package of this name.
    Install(&'a str),
    /// Removing the package of this name, and no other.
    Remove(&'a str),
    /// Updating every installed package.
    Updates,
}

impl<'a> DryRun<'a> {
    /// Refuses a package name [`is_valid_preview_package_name`] does not take.
    pub fn validate(&self) -> Result<(), ActionError> {
        match self {
            Self::Install(name) | Self::Remove(name) if !is_valid_preview_package_name(name) => {
                Err(ActionError::invalid_input("Invalid package name"))
            }
            _ => Ok(()),
        }
    }

    /// Whether the command depends on every repository having an index on
    /// disk ([`needs_index`](super::needs_index)), and so takes what that
    /// answers as [`command`](Self::command)'s `index_missing`.
    pub const fn reads_indexes_from_disk(&self) -> bool {
        matches!(self, Self::Install(_))
    }

    /// The program and the arguments of the dry run, for a valid name.
    ///
    /// An update always fetches the repository indexes in memory (`-M`), so
    /// that it runs as the person with a system index they cannot write. An
    /// install does when `index_missing` says a repository has no index on
    /// disk.
    pub fn command(&self, index_missing: bool) -> Result<(&'static str, Vec<&'a str>), ActionError> {
        self.validate()?;
        Ok(match *self {
            Self::Install(name) if index_missing => (XBPS_INSTALL, vec!["-M", "-n", "--", name]),
            Self::Install(name) => (XBPS_INSTALL, vec!["-n", "--", name]),
            Self::Remove(name) => (XBPS_REMOVE, vec!["-n", "--", name]),
            Self::Updates => (XBPS_INSTALL, vec!["-M", "-u", "-n"]),
        })
    }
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
    let (name, _) = split_preview_package_identifier(id).ok()?;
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

/// Whether the rows of [`DryRun::Updates`] are only the update of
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

/// The installed packages by name: each one's identifier and its installed
/// size in bytes.
pub type InstalledSizes = HashMap<String, (String, u64)>;

/// What a dry run says a transaction would do.
#[derive(Debug, PartialEq)]
pub struct TransactionPreview {
    /// One line per package the transaction touches, in the dry run's order.
    pub rows: Vec<String>,
    /// The bytes to fetch from repositories that are not on this machine.
    pub download: u128,
    /// The change in the bytes installed.
    pub disk_change: i128,
}

/// Reads the rows a dry run printed (`text`) against the sizes of what is
/// installed now.
///
/// The lines with which `-M` announces that it fetches an index are passed
/// over. An archive counts toward the download only when its repository is
/// named by a URL: a repository on this machine hands its archive over
/// without a transfer.
pub fn summarize_dry_run(text: &str, installed: &InstalledSizes) -> Result<TransactionPreview, ActionError> {
    let mut plan = TransactionPreview {
        rows: Vec::new(),
        download: 0,
        disk_change: 0,
    };
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        if line.starts_with("[*] Updating repository ") {
            continue;
        }
        let columns: Vec<_> = line.split_whitespace().collect();
        let [id, action, _arch, repo, size, archive] = columns.as_slice() else {
            return Err(ActionError::corrupt_state(format!(
                "Unexpected XBPS transaction row: {line}"
            )));
        };
        let size = size
            .parse::<u64>()
            .map_err(|_| ActionError::corrupt_state("Invalid installed size"))?;
        let archive = archive
            .parse::<u64>()
            .map_err(|_| ActionError::corrupt_state("Invalid download size"))?;
        let remote_bytes = if repo.contains("://") { u128::from(archive) } else { 0 };
        let (name, _) = split_preview_package_identifier(id)?;
        let mut label = format!("{action}   {id}");
        match *action {
            "install" => {
                plan.disk_change += i128::from(size);
                plan.download += remote_bytes;
            }
            "update" | "reinstall" | "downgrade" => {
                let (old_id, old_size) = installed.get(name).ok_or_else(|| {
                    ActionError::corrupt_state(format!("Installed size unavailable for {name}. Refresh the preview."))
                })?;
                plan.disk_change += i128::from(size) - i128::from(*old_size);
                plan.download += remote_bytes;
                label = format!("{action}   {old_id} → {id}");
            }
            "remove" => {
                plan.disk_change -= i128::from(size);
                if let Some((old_id, _)) = installed.get(name) {
                    label = format!("{action}   {old_id}");
                }
            }
            "configure" | "hold" => (),
            other => {
                return Err(ActionError::corrupt_state(format!(
                    "Unknown XBPS transaction action: {other}"
                )));
            }
        }
        plan.rows.push(label);
    }
    Ok(plan)
}
