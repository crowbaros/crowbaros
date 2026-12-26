// SPDX-License-Identifier: MIT
//! `software update-everything`: the one act that brings Void's packages, and
//! the Void packages vendor apps need, up to date after a snapshot.
//!
//! A caller says which parts there are and names packages. It never hands
//! over an act or a command: the root helper makes every act itself, so the
//! title of the ask is always true.

use super::{MAX_PACKAGES_PER_ACT, is_valid_xbps_package_name};
use crate::utc;
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

/// Most apps one update brings packages for, so that its ask stays within
/// the acts Fulcrum draws in one.
pub const MAX_UPDATE_APPS: usize = 28;

/// Most packages a caller asks an update's clean-up to keep.
pub const MAX_KEPT_PACKAGES: usize = 512;

/// How many of an update's snapshots are kept, the newest.
pub const UPDATE_SNAPSHOTS_KEPT: usize = 3;

const UPDATE_LABEL_START: &str = "update-";

/// Whether `name` is a vendor app's name: 1 to 64 lowercase letters, digits,
/// dots, underscores, or hyphens, starting with a letter or digit.
pub fn is_valid_app_name(name: &str) -> bool {
    let letter_or_digit = |b: &u8| b.is_ascii_lowercase() || b.is_ascii_digit();
    name.len() <= 64
        && name.as_bytes().first().is_some_and(letter_or_digit)
        && name.bytes().all(|b| letter_or_digit(&b) || b"._-".contains(&b))
}

/// The label of the snapshot an update makes at `seconds`, a Unix time:
/// `update-YYYYMMDD-HHMMSS`, in UTC.
pub fn update_snapshot_label(seconds: u64) -> String {
    let digits = utc::compact(seconds);
    let (date, time) = digits.split_at(digits.len() - 6);
    format!("{UPDATE_LABEL_START}{date}-{time}")
}

/// Whether `label` is one an update gives its snapshot. No other act makes a
/// snapshot with such a label, so one that has it is always an update's.
pub fn is_update_snapshot_label(label: &str) -> bool {
    update_snapshot_time(label).is_some()
}

/// When the snapshot of an update with this label was made, in Unix seconds,
/// or `None` for a label no update gives.
pub fn update_snapshot_time(label: &str) -> Option<u64> {
    let (date, time) = label.strip_prefix(UPDATE_LABEL_START)?.split_once('-')?;
    (date.len() == 8 && time.len() == 6)
        .then(|| utc::from_compact(&format!("{date}{time}")))
        .flatten()
}

/// The reason `snapshots create` refuses a label only an update gives.
pub const UPDATE_LABEL_REFUSED: &str = "Labels like this one are kept for updates. Choose another.";

/// The reason the system's software stays as it is while a restore waits for
/// the next restart, which would undo any change to it.
pub const RESTORE_WAITS: &str = "Your system goes back to a snapshot at the next restart. Restart first.";

/// The Void packages a vendor app needs for its new release.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppPackages {
    pub name: String,
    pub packages: Vec<String>,
}

/// The arguments of `software update-everything`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateRequest {
    /// Whether a snapshot is made first. When it cannot be, nothing else runs.
    pub snapshot: bool,
    /// Whether every Void package is updated.
    pub system: bool,
    /// The apps that need Void packages, in the order they are installed.
    pub apps: Vec<AppPackages>,
    /// Whether what the update leaves behind goes: old kernels, packages
    /// nothing uses, and downloads. It runs only once every Void package was
    /// updated.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_up: Option<CleanUpRequest>,
}

/// What an update's clean-up may not remove. The root helper decides alone
/// what is safe to remove, and a caller can only take away from that.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanUpRequest {
    /// Packages that stay, such as those a vendor app uses.
    pub keep: Vec<String>,
}

impl CleanUpRequest {
    /// Refuses too many names, and one that is no package's.
    pub fn check(&self) -> Result<(), String> {
        if self.keep.len() > MAX_KEPT_PACKAGES {
            return Err(format!(
                "A clean-up keeps at most {MAX_KEPT_PACKAGES} packages by name."
            ));
        }
        match self.keep.iter().find(|name| !is_valid_xbps_package_name(name)) {
            Some(bad) => Err(format!("Invalid XBPS package name '{}'.", bad.escape_default())),
            None => Ok(()),
        }
    }
}

/// What a caller answers [`super::RootReply::YourTurn`] with, once it has put
/// the apps' own files in place.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum UpdateTurn {
    /// The clean-up begins. It removes no more than the ask showed, less what
    /// this keeps.
    GoOn { keep: Vec<String> },
}

impl UpdateRequest {
    /// Refuses a request that asks for nothing, for too much, or names an app
    /// or a package that is none.
    pub fn check(&self) -> Result<(), String> {
        if !self.system && self.apps.is_empty() {
            return Err("An update needs the system or an app to update.".into());
        }
        if self.apps.len() > MAX_UPDATE_APPS {
            return Err(format!("An update brings packages for at most {MAX_UPDATE_APPS} apps."));
        }
        let mut named = BTreeSet::new();
        for app in &self.apps {
            if !is_valid_app_name(&app.name) {
                return Err(format!("'{}' is not an app's name.", app.name.escape_default()));
            }
            if !named.insert(&app.name) {
                return Err(format!("The app '{}' is named twice.", app.name));
            }
            if app.packages.is_empty() || app.packages.len() > MAX_PACKAGES_PER_ACT {
                return Err(format!(
                    "The app '{}' takes between 1 and {MAX_PACKAGES_PER_ACT} packages.",
                    app.name
                ));
            }
            if let Some(bad) = app.packages.iter().find(|name| !is_valid_xbps_package_name(name)) {
                return Err(format!("Invalid XBPS package name '{}'.", bad.escape_default()));
            }
        }
        match &self.clean_up {
            Some(_) if !self.system => Err("An update cleans up only after it updated the system.".into()),
            Some(clean_up) => clean_up.check(),
            None => Ok(()),
        }
    }
}

/// A part of an update, as [`super::RootReply::Step`] names it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStep {
    Snapshot,
    System,
    /// The Void packages of one app.
    App,
    CleanUp,
}

/// Where a part of an update is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UpdateStepState {
    Begins,
    Done,
    Failed,
}

/// How a part of an update ended: with nothing to say, or with why it failed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdatePart {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// How one app's Void packages went.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AppPackagesPart {
    pub name: String,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

/// What an update's clean-up removed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CleanedUp {
    /// The versions of the kernels that went.
    pub kernels: Vec<String>,
    /// The packages that went, which nothing used.
    pub packages: Vec<String>,
    /// How many downloaded package files went.
    pub downloads: usize,
    /// How much all of it held. What a snapshot still holds is free once that
    /// snapshot goes.
    pub bytes: u64,
    /// What could not be removed or looked at, and why.
    pub problems: Vec<String>,
}

impl CleanedUp {
    /// A clean-up that removed nothing, and why.
    pub fn none(why: String) -> Self {
        Self {
            problems: vec![why],
            ..Self::default()
        }
    }
}

/// Why the machine has to restart before all of an update is in use.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RestartReason {
    /// The next boot uses another kernel than the running one.
    Kernel,
    /// The running NVIDIA module is not of the installed driver.
    GraphicsDriver,
    /// The C library that every running program holds was replaced.
    CoreLibrary,
}

/// What the root helper answers once an update began. An error in its place
/// means that nothing was changed.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UpdateAnswer {
    /// The label of the snapshot made first.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot: Option<String>,
    /// The older updates' snapshots that went.
    pub removed_snapshots: Vec<String>,
    /// How updating Void's packages went, when it was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub system: Option<UpdatePart>,
    pub apps: Vec<AppPackagesPart>,
    /// What the clean-up removed, when it ran.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clean_up: Option<CleanedUp>,
    pub restart: Vec<RestartReason>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root_helper::is_valid_snapshot_label;
    use proptest::prelude::*;

    fn app(name: &str, packages: &[&str]) -> AppPackages {
        AppPackages {
            name: name.into(),
            packages: packages.iter().map(ToString::to_string).collect(),
        }
    }

    fn of_apps(apps: Vec<AppPackages>) -> UpdateRequest {
        UpdateRequest {
            snapshot: true,
            system: false,
            apps,
            clean_up: None,
        }
    }

    fn cleaning(system: bool, keep: &[String]) -> UpdateRequest {
        UpdateRequest {
            system,
            clean_up: Some(CleanUpRequest { keep: keep.to_vec() }),
            ..of_apps(vec![app("spotify", &["nss"])])
        }
    }

    #[test]
    fn a_request_is_checked_before_any_ask() {
        let many: Vec<String> = (0..=MAX_PACKAGES_PER_ACT).map(|n| format!("p{n}")).collect();
        let kept: Vec<String> = (0..=MAX_KEPT_PACKAGES).map(|n| format!("p{n}")).collect();
        let every_app = |count: usize| (0..count).map(|n| app(&format!("app{n}"), &["nss"])).collect();
        for good in [
            UpdateRequest {
                system: true,
                ..UpdateRequest::default()
            },
            of_apps(vec![app("spotify", &["nss", "libcurl-gnutls"]), app("7zip", &["bash"])]),
            of_apps(every_app(MAX_UPDATE_APPS)),
            cleaning(true, &kept[1..]),
            cleaning(true, &[]),
        ] {
            good.check().unwrap();
        }
        for (bad, why) in [
            (UpdateRequest::default(), "needs the system or an app"),
            (of_apps(every_app(MAX_UPDATE_APPS + 1)), "at most 28 apps"),
            (of_apps(vec![app("spotify", &[])]), "between 1 and 64 packages"),
            (
                of_apps(vec![AppPackages {
                    name: "spotify".into(),
                    packages: many,
                }]),
                "between 1 and 64 packages",
            ),
            (of_apps(vec![app("spotify", &["-y"])]), "Invalid XBPS package name"),
            (of_apps(vec![app("../etc", &["nss"])]), "is not an app's name"),
            (of_apps(vec![app("Run this", &["nss"])]), "is not an app's name"),
            (
                of_apps(vec![app("spotify", &["nss"]), app("spotify", &["bash"])]),
                "named twice",
            ),
            (cleaning(true, &kept), "at most 512 packages"),
            (cleaning(true, &["-R".into()]), "Invalid XBPS package name"),
            (cleaning(false, &[]), "only after it updated the system"),
        ] {
            let refused = bad.check().unwrap_err();
            assert!(refused.contains(why), "{refused}");
        }
    }

    #[test]
    fn an_updates_label_is_told_from_the_persons_own() {
        assert_eq!(update_snapshot_label(1_798_211_100), "update-20261225-150500");
        for label in [
            "update-2",
            "Before_update-2",
            "update-20261225",
            "update-20261325-150500",
            "update-20261225-246060",
            "update-2026122-5150500",
            "update-20261225-1505000",
            "Update-20261225-150500",
            "update-20261225-150500-mine",
        ] {
            assert!(!is_update_snapshot_label(label), "{label}");
        }
    }

    proptest! {
        #[test]
        fn a_label_an_update_gives_is_one_and_every_store_takes_it(seconds in 0..253_402_300_800_u64) {
            let label = update_snapshot_label(seconds);
            prop_assert!(is_update_snapshot_label(&label));
            prop_assert!(is_valid_snapshot_label(&label));
            prop_assert_eq!(update_snapshot_time(&label), Some(seconds));
        }

        #[test]
        fn a_label_that_reads_as_an_updates_is_a_valid_one(label in "[uU]pdate-[0-9]{7,9}-[0-9]{5,7}|.{0,30}") {
            prop_assert!(!is_update_snapshot_label(&label) || is_valid_snapshot_label(&label));
        }
    }
}
