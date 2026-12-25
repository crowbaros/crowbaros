// SPDX-License-Identifier: MIT
//! The preview of a package transaction: the dry runs XBPS is asked for, and
//! the reader of the rows they print.
//!
//! Nothing here runs a process or reads a file. [`DryRun::command`] gives
//! the program and its arguments to the caller that runs it, and
//! [`summarize_dry_run`] reads what the program printed. The sizes of what
//! is installed come from XBPS's package database at [`PACKAGE_DATABASE`],
//! which is XML: the caller reads it, so that this library links no XML
//! reader.
//!
//! While [`XBPS_PACKAGE`] itself has an update, XBPS lists that update and
//! what is tied to it, and holds every other one back. What it holds back is
//! asked for in a second dry run, [`DryRun::UpdatesInRoot`], against a root
//! whose package database has no `xbps` in it, and
//! [`join_update_dry_runs`] puts the two together.

#[cfg(test)]
mod tests;

use super::xbps::split_package_identifier;
use crate::error::ActionError;
use std::collections::HashMap;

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
pub const XBPS_PACKAGE: &str = "xbps";

/// The folders XBPS reads its settings and repositories from, under the root
/// it works on.
pub const XBPS_CONFIG_FOLDERS: [&str; 2] = ["/etc/xbps.d", "/usr/share/xbps.d"];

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
    /// Removing the package of this name, with what only it needed.
    Remove(&'a str),
    /// Updating every installed package.
    Updates,
    /// Updating every package in the package database of the root at this
    /// path. The root needs only [`PACKAGE_DATABASE`] and
    /// [`XBPS_CONFIG_FOLDERS`]. XBPS refuses an update larger than the space
    /// left where the root is, so it belongs on the system's own disk.
    UpdatesInRoot(&'a str),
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
            Self::Remove(name) => (XBPS_REMOVE, vec!["-R", "-n", "--", name]),
            Self::Updates => (XBPS_INSTALL, vec!["-M", "-u", "-n"]),
            Self::UpdatesInRoot(root) => (XBPS_INSTALL, vec!["-M", "-u", "-n", "-r", root]),
        })
    }
}

fn row_package_and_action(row: &str) -> Option<(&str, &str)> {
    let mut columns = row.split_whitespace();
    let (name, _) = split_preview_package_identifier(columns.next()?).ok()?;
    Some((name, columns.next()?))
}

/// Whether the rows of [`DryRun::Updates`] are only the update of
/// [`XBPS_PACKAGE`] and what is tied to it, with every other update held
/// back until that one is made.
pub fn holds_updates_back(updates: &str) -> bool {
    updates
        .lines()
        .filter_map(row_package_and_action)
        .any(|(name, action)| name == XBPS_PACKAGE && action != "hold")
}

/// The rows of a whole update: those of `xbps_first`, the update of
/// [`XBPS_PACKAGE`], then those of `rest`, the dry run without that package.
///
/// A package in both is changed by the first and keeps that row, unless the
/// rest removes it.
pub fn join_update_dry_runs(xbps_first: &str, rest: &str) -> String {
    let actions = |text| -> HashMap<_, _> { str::lines(text).filter_map(row_package_and_action).collect() };
    let (first_actions, rest_actions) = (actions(xbps_first), actions(rest));
    let removed_after = |name| rest_actions.get(name) == Some(&"remove") && first_actions[name] != "remove";
    let kept_first = xbps_first
        .lines()
        .filter(|row| row_package_and_action(row).is_none_or(|(name, _)| !removed_after(name)));
    let kept_rest = rest.lines().filter(|row| {
        row_package_and_action(row).is_none_or(|(name, _)| !first_actions.contains_key(name) || removed_after(name))
    });
    kept_first.chain(kept_rest).collect::<Vec<_>>().join("\n")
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
            "remove" => plan.disk_change -= i128::from(size),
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
