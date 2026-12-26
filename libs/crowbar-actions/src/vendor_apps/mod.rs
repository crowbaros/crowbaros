// SPDX-License-Identifier: MIT
//! Vendor app OS actions (`vendor-apps list`, `vendor-apps show`,
//! `vendor-apps save`, `vendor-apps discard`, `vendor-apps install`,
//! `vendor-apps remove`, `vendor-apps update`, `vendor-apps check`,
//! `vendor-apps add-website`, `vendor-apps next`): their
//! arguments and answers, the recipe a person or the Agent saves, and the port
//! the actions are carried out through.
//!
//! Nothing here downloads, checks, or unpacks. The engine that does is the
//! `crowbar-vendor-apps` crate, which implements [`VendorAppsPort`].

pub mod catalog;
pub mod drawing;
pub mod recipe;

use crate::error::ActionError;
use crate::job::{NextStep, OnProgress};
use crowbar_ipc::package_use::PackageFiles;
use recipe::{AppKind, EntryInput, Group, Next, RootCommand, TakenFrom};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The link that opens Software on Updates, which Software's launcher entry
/// passes on.
pub const PACKAGES_VENDOR_APPS_LINK: &str = "crowbar-packages://vendor-apps";

/// Empty arguments object for `vendor-apps list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsListArgs {}

/// Arguments for `vendor-apps show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsShowArgs {
    pub name: String,
    /// Whether to look up its latest release too, which reads the network.
    #[serde(default)]
    pub release: bool,
}

/// Arguments for `vendor-apps save`.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSaveArgs {
    pub name: String,
    #[serde(default)]
    pub recipe: Option<EntryInput>,
    #[serde(default)]
    pub toml: Option<String>,
    #[serde(default)]
    pub check_release: Option<bool>,
}

/// Arguments for `vendor-apps install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsInstallArgs {
    pub name: String,
    /// The SHA-256, in hex, of the recipe's TOML as the caller read it. An
    /// install of a recipe that has changed since is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub revision: Option<String>,
    /// The [`id`](VendorAppRelease::id) of the release as the caller read it.
    /// An install that would take another one is refused.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
}

/// Arguments for `vendor-apps remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsRemoveArgs {
    pub name: String,
    /// Whether to move what the app keeps of its own to the Trash.
    #[serde(default)]
    pub trash: bool,
}

/// Arguments for `vendor-apps discard`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsDiscardArgs {
    pub name: String,
}

/// Arguments for `vendor-apps next`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsNextArgs {
    pub name: String,
    /// Whether to begin the step too, where it is not done, for the address it
    /// goes on at.
    #[serde(default)]
    pub begin: bool,
}

/// Arguments for `vendor-apps update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsUpdateArgs {
    #[serde(default)]
    pub names: Vec<String>,
}

/// Arguments for `vendor-apps check`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsCheckArgs {
    #[serde(default)]
    pub names: Vec<String>,
}

/// Arguments for `vendor-apps add-website`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsAddWebsiteArgs {
    /// The website's address, as a person would type it.
    pub address: String,
    /// What to call it, in place of the name the site gives itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// A PNG or SVG file to use in place of the site's icon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<PathBuf>,
}

/// A website as the person was shown it before it is added.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShownWebsite<'a> {
    pub address: &'a str,
    pub name: &'a str,
    /// Its icon as a PNG. Without one its app has the symbol for websites.
    pub icon: Option<&'a [u8]>,
}

/// One vendor app entry returned by `vendor-apps list`. What it has none of is
/// left out, so that a long list is still short.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSummary {
    pub name: String,
    /// The app's name as people know it.
    pub title: String,
    pub description: String,
    pub kind: AppKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub group: Option<Group>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub maker: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub updates_itself: Option<bool>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub needs_root: bool,
    /// `shipped` or `person`, `missing` for an installed app with no recipe,
    /// or `refused` for one whose recipe cannot be used.
    pub source: String,
    /// Whether it is the person's recipe in the place of a shipped one.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub replaces_shipped: bool,
    /// The recipe's file, where CrowbarOS does not ship it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe_path: Option<String>,
    /// Where a download's releases are, or a web app's host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub origin: Option<String>,
    /// The Void packages that are the app, the app itself first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub packages: Vec<String>,
    /// The page a web app opens at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The ID of its launcher entry, which it has or gets on install.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    pub installed: bool,
    /// Its folder in the home, while its record is there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installed_path: Option<String>,
    /// Whether part of what the app needs of the system is not set up, which
    /// an install then does.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub setup_unfinished: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version_error: Option<String>,
}

impl VendorAppSummary {
    /// Whether root has none of its files in place although the home still has
    /// its record, as after a snapshot is restored. It can be installed again
    /// or removed.
    pub fn files_are_missing(&self) -> bool {
        !self.installed && self.installed_path.is_some()
    }
}

/// Result returned by `vendor-apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppList {
    pub apps: Vec<VendorAppSummary>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
}

/// Detailed view of one vendor app returned by `vendor-apps show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppDetails {
    pub name: String,
    /// The app's name as people know it.
    pub title: String,
    pub description: String,
    pub kind: AppKind,
    pub group: Option<Group>,
    pub maker: Option<String>,
    pub about: Option<String>,
    pub notes: Vec<String>,
    pub homepage: Option<String>,
    pub format: Option<String>,
    pub updates_itself: Option<bool>,
    pub needs_root: bool,
    /// `shipped` or `person`, `missing` for an installed app with no recipe,
    /// or `refused` for one whose recipe cannot be used.
    pub source: String,
    pub replaces_shipped: bool,
    pub recipe_path: Option<String>,
    /// Why the recipe at `recipe_path` cannot be used.
    pub recipe_error: Option<String>,
    pub toml: Option<String>,
    pub origin: Option<String>,
    /// Where the files of an installed download came from, or where its recipe
    /// takes them from while it is not installed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_from: Option<TakenFrom>,
    /// The commands of the recipe that run as the person, but for one that only
    /// asks for the version. Each is one line, as a shell reads it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands: Vec<String>,
    /// The commands that installing it adds to the person's own.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub commands_added: Vec<String>,
    /// Why no update takes an app installed with a recipe of the person's own
    /// until they install it again. That its release moved is only found where
    /// the latest release was asked for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub held: Option<Held>,
    /// The page a web app opens at.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub address: Option<String>,
    /// The ID of its launcher entry, which it has or gets on install.
    pub entry: Option<String>,
    pub installed: bool,
    pub version: Option<String>,
    pub version_error: Option<String>,
    /// The processes of an installed app that run now, which an update would
    /// replace the program of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<VendorAppProcess>,
    /// Its folder in the home, while its record is there.
    pub installed_path: Option<String>,
    pub links: BTreeMap<String, String>,
    pub creates: Vec<String>,
    /// The Void packages it needs, or is.
    pub root_packages: Vec<String>,
    pub root_install: Vec<RootCommand>,
    pub root_remove: Vec<RootCommand>,
    /// What root puts in a folder of its own, for an app with system files.
    pub system: Option<VendorAppSystem>,
    /// The Void packages of `root_packages` that are not installed.
    pub missing_packages: Vec<String>,
    /// The room those take once installed, with what they need themselves,
    /// where the latest release was asked for and Void's index says it.
    pub missing_packages_bytes: Option<u64>,
    /// The Void packages that go with an installed app when it is removed:
    /// those installed for it that nothing else needs, and of a Void app its
    /// own package and those of its others that need that one, whoever
    /// installed them.
    pub removes_packages: Vec<String>,
    /// Why it is not known which packages go, so that none does.
    pub removes_packages_error: Option<String>,
    /// What the app keeps of its own in the home, which removing it leaves
    /// there unless the person has it moved to the Trash.
    pub keeps: Vec<VendorAppKeeps>,
    /// Why removing the app with what it keeps moved to the Trash is refused,
    /// whatever runs: it is not known what the app keeps or whether another
    /// app uses it too, or the Trash cannot be used.
    pub trash_error: Option<String>,
    /// The processes that run from an installed app's folders or have a file
    /// open there. Until they end, removing the app with what it keeps moved to
    /// the Trash is refused. None is named for an app with a step of its own
    /// before its removal, since that step may end them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub trash_waits_for: Vec<VendorAppProcess>,
    /// Where the person's own work can be, which is not the app's to delete. Of
    /// an installed app, only the folders with something in them.
    pub work: Vec<String>,
    /// What is in those paths.
    pub holds: Option<String>,
    /// What an app of Void's packages needs of the system. None for any other.
    pub setup: Option<VendorAppSetup>,
    /// The step left to the person once it is installed. Whether it is done is
    /// for `vendor-apps next` to say, which runs a program of the app's.
    pub next: Option<NextStep>,
    /// Its latest release, where that was asked for and found.
    pub latest: Option<VendorAppRelease>,
    /// Why the latest release that was asked for cannot be had.
    pub latest_error: Option<String>,
}

impl VendorAppDetails {
    /// Whether root has none of its files in place although the home still has
    /// its record, as after a snapshot is restored. It can be installed again
    /// or removed.
    pub fn files_are_missing(&self) -> bool {
        !self.installed && self.installed_path.is_some()
    }
}

/// The files of an app that root puts in a folder of its own, which only root
/// can change.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSystem {
    /// The folder they are in, or go in. `None` where nothing says it.
    pub folder: Option<String>,
    /// The one release CrowbarOS lists, which an install puts there.
    pub release: Option<String>,
    /// How many files that release has. The ask names each.
    pub files: Option<usize>,
    /// The files that run in a group of their own. Every other belongs to
    /// root's group.
    pub programs: Vec<VendorAppSystemProgram>,
    /// Those groups, which root adds where they are missing.
    pub groups: Vec<String>,
    /// The release in the folder now, as the root helper says it.
    pub in_place: Option<String>,
    /// Whether an act on them is under way, or was cut short.
    pub changing: bool,
    /// Why part of this is not known. That `in_place` is `None` then says
    /// nothing.
    pub error: Option<String>,
}

/// A program of an app's that runs in a group of its own.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSystemProgram {
    /// Its path in the folder.
    pub path: String,
    /// Its permissions, such as `2755`.
    pub mode: String,
    pub group: String,
}

/// Why no update takes an app until the person installs it again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Held {
    pub why: HeldBy,
    /// Where installing it again takes the files from.
    pub taken_from: TakenFrom,
}

/// What an app is held by.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HeldBy {
    /// The recipe is another one than the app was installed with.
    RecipeChanged,
    /// It is not noted which recipe the app was installed with. It may be this
    /// very one.
    RecipeNotNoted,
    /// The recipe is the same, and its release has the file or its checksum in
    /// a place that was not named when the app was installed.
    ReleaseMoved,
}

/// What an app of Void's packages needs of the system besides them.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSetup {
    /// Whether the app is installed and part of this is not done: a service is
    /// off or not running, one of `missing_packages` is needed too, or, with neither, a
    /// command of `root_install` did not run or no longer holds.
    pub unfinished: bool,
    /// The services an install turns on.
    pub services: Vec<String>,
    /// Those of `services` that are off, or on and not running, for an
    /// installed app.
    pub services_off: Vec<String>,
    /// Those of `services` that removing the app turns off: it turned them on
    /// and no other app needs them, or they go with its packages.
    pub turns_off: Vec<String>,
    /// Why the installed app cannot be removed: the packages that need it, or
    /// `CrowbarOS` where it is part of the system.
    pub needed_by: Vec<String>,
    /// One sentence that says what a removal leaves on the machine outside the
    /// home.
    pub stays: Option<String>,
}

impl From<&Next> for NextStep {
    fn from(next: &Next) -> Self {
        Self {
            label: next.label.clone(),
            says: next.says.clone(),
        }
    }
}

/// Result returned by `vendor-apps next`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppNextResult {
    pub name: String,
    pub done: bool,
    /// The `https` address the step goes on at, once it is begun. It is the
    /// caller's to open.
    pub link: Option<String>,
}

/// A path an app keeps of its own, from the home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppKeeps {
    pub path: String,
    /// What its files hold, links not followed, for an installed app. `None`
    /// when nothing is there.
    pub bytes: Option<u64>,
    /// The other installed apps that use it too, so that removing this one
    /// leaves it. That none is named says nothing while
    /// [`trash_error`](VendorAppDetails::trash_error) says it is not known.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_by: Vec<String>,
}

/// An app's latest release, which an install would take.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppRelease {
    pub release: String,
    /// The size of the download, where the release or its server says it.
    pub bytes: Option<u64>,
    /// Where its checksum is published.
    pub checksum_source: String,
    /// Where the files of this release are. None for an app of Void's packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub taken_from: Option<TakenFrom>,
    /// The SHA-256, in hex, of the recipe and of the release as they are told
    /// here: its version, the file and its places, its checksum and what gives
    /// that. An install takes it to be held to them. None for an app of Void's
    /// packages.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
}

/// Live release probe returned by `vendor-apps save` when `check_release` is true.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckedRelease {
    pub origin: String,
    pub release: String,
    pub asset: String,
    /// The checksum the release gives the file: a SHA-256, or a SHA-512
    /// where that is what its origin publishes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha512: Option<String>,
    pub checksum_source: String,
}

/// Result returned by `vendor-apps save`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSaveResult {
    pub name: String,
    pub path: String,
    pub replaces_shipped: bool,
    pub needs_root: bool,
    pub toml: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_release: Option<CheckedRelease>,
}

/// Result returned by `vendor-apps install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppInstallResult {
    pub name: String,
    /// Where it comes from: a release's origin, a web app's address, or Void.
    pub origin: String,
    /// The release, the file taken from it and that file's checksums, which
    /// only a download has.
    pub release: Option<String>,
    pub asset: Option<String>,
    pub sha256: Option<String>,
    pub sha512: Option<String>,
    /// The app's folder. None for an app of Void's packages.
    pub installed_path: Option<String>,
    pub version: Option<String>,
    pub links: Vec<String>,
    pub desktop_entries: Vec<String>,
    pub root_acts_ran: usize,
    /// The step left to the person now.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub next: Option<NextStep>,
}

/// Result returned by `vendor-apps remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppRemoveResult {
    pub name: String,
    /// The app's folder. None for an app of Void's packages.
    pub removed_path: Option<String>,
    pub removed_links: Vec<String>,
    pub removed_creates: Vec<String>,
    pub removed_desktop_files: usize,
    /// The person's own recipe of a web app, which goes with it.
    pub removed_recipe: Option<String>,
    pub root_acts_ran: usize,
    /// The app's own processes still running once it is removed: each one
    /// whose program is in the app's folder or in what the app keeps, but for
    /// a kept path another app uses too. While `kept_error` is set, only the
    /// app's folder counts.
    pub still_running: Vec<VendorAppProcess>,
    /// What the app keeps of its own in the home, and left there.
    pub kept: Vec<VendorAppKept>,
    /// Why it is not known whether what is in `kept` is this app's alone, so
    /// that none of it is to be deleted.
    pub kept_error: Option<String>,
    /// What the paths in `kept` can hold, as the app's recipe says it, such
    /// as text the person never saved to a file.
    pub holds: Option<String>,
    /// Where the person's own work can be, of the folders left that hold
    /// anything. It is not the app's to delete.
    pub work: Vec<String>,
    /// The Void packages that went with it.
    pub removed_packages: Vec<String>,
    /// The services that were turned off.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub turned_off: Vec<String>,
    /// One sentence that says what stays on the machine outside the home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stays: Option<String>,
    /// What was moved to the Trash, by the full path it had.
    pub trashed: Vec<String>,
}

/// What a removal's output says of another app that lost a package it needs,
/// between the package and the app that was removed.
pub const LOST_A_PACKAGE: &str = ", which went with";

/// What a [`trash_error`](VendorAppDetails::trash_error) and a
/// [`kept_error`](VendorAppRemoveResult::kept_error) say after the app's name
/// when it is not known whether another app uses what it keeps too.
pub const WHOSE_IS_UNKNOWN: &str = "keeps is its alone is not known";

/// The line of a removal's output that begins the list of the app's own
/// processes still running, after the app's name.
pub const OWN_STILL_RUN: &str = "'s own processes still run:";

/// The line of an update's output that says the app was running and still
/// runs the version before, after the app's name.
pub const RUNS_ITS_OLD_VERSION: &str = " still runs its old version. Close it and open it again to use the new one.";

/// The same line for an app with system files. Such an app ends when root puts
/// others in their place, and what stays is a program it left in the
/// background, which has no window to close.
pub const A_PART_IS_OLD: &str = " has a part in the background that runs its old version until you restart.";

/// What a refused removal's error ends with once root has done its part, such
/// as removing the Void packages that were installed for the app.
pub const ROOT_PART_IS_DONE: &str = "What it needed root for is done already.";

/// What a failed install's error ends with when the app is there and part of
/// its setup is not done.
pub const SETUP_IS_LEFT: &str = "It is installed, and its setup is unfinished. Install it again to finish that.";

/// Result returned by `vendor-apps discard`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppDiscardResult {
    pub name: String,
    /// Where the recipe file was, before it went to the Trash.
    pub path: String,
}

/// A process of the app's own, left running.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppProcess {
    pub pid: u32,
    /// Its command line, its arguments joined by spaces.
    pub command: String,
}

/// A path the app keeps of its own, left in the home.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppKept {
    pub path: String,
    /// What its files hold, in bytes, links not followed.
    pub bytes: u64,
    /// The other installed apps that use it too.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub used_by: Vec<String>,
}

/// Per-app outcome in `vendor-apps update`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppUpdateItem {
    pub name: String,
    pub status: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    pub root_acts_ran: usize,
}

/// Result returned by `vendor-apps update`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppUpdateResult {
    pub results: Vec<VendorAppUpdateItem>,
}

/// What `vendor-apps check` found for one installed app.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VendorAppCheckStatus {
    /// A release newer than the installed one is out, and `vendor-apps update` would install it.
    Available,
    /// The installed release is the latest.
    UpToDate,
    /// The app keeps itself up to date, so it was not looked up.
    UpdatesItself,
    /// It is a website, which has no release.
    NothingToUpdate,
    /// It comes from Void's packages, which `software update-everything`
    /// updates together.
    WithSystem,
    /// Its vendor could not be reached: offline, or its server down.
    Unreachable,
    /// Its latest release was found and could not be used: its recipe is
    /// unsupported, or the release has no file for this machine.
    Failed,
    /// No update takes it: its recipe is gone or cannot be used, or it stays as
    /// it is until the person installs it again, as [`HeldBy`] says why.
    Held,
}

/// Per-app outcome in `vendor-apps check`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppCheckItem {
    pub name: String,
    /// How it is named to people, as [`label`] has it.
    pub label: String,
    pub status: VendorAppCheckStatus,
    /// The latest release's tag, where it was looked up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub release: Option<String>,
    /// The version the installed app reports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Why there is no release for it, or why an update of everything leaves
    /// the one available to an update of its own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// For an app with a release available, its own processes running now,
    /// which an update would replace the program of.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub running: Vec<VendorAppProcess>,
    /// For an app with a release available, the bytes to download, where the
    /// release says them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download: Option<u64>,
}

/// How an app is named to people: by its title, with its recipe's file name
/// beside it unless CrowbarOS ships the recipe, since a recipe can give any
/// title. One that is installed and has no recipe is titled by its own file name,
/// which stands beside that only where another app has the same title.
pub fn label(title: &str, name: &str, is_shipped: bool) -> String {
    if is_shipped {
        title.to_string()
    } else {
        format!("{title} ({name})")
    }
}

impl VendorAppCheckItem {
    /// Whether an update of everything leaves its release to an update of its
    /// own, as its `message` says why.
    pub fn is_updated_alone(&self) -> bool {
        self.status == VendorAppCheckStatus::Available && self.message.is_some()
    }
}

/// Result returned by `vendor-apps check`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppCheckResult {
    pub results: Vec<VendorAppCheckItem>,
}

impl VendorAppCheckResult {
    /// Each app with a release available, and that release.
    pub fn available(&self) -> impl Iterator<Item = (&str, &str)> {
        self.results
            .iter()
            .filter_map(|item| match (item.status, &item.release) {
                (VendorAppCheckStatus::Available, Some(release)) => Some((item.name.as_str(), release.as_str())),
                _ => None,
            })
    }
}

/// What carries out the ten `vendor-apps` actions. The engine in
/// `crowbar-vendor-apps` implements it, and a program that can install hands
/// that engine to [`crate::dispatch::DispatchContext`].
///
/// An act that needs root sends its root acts to Base's root helper at
/// `root_helper_socket`, and `on` takes what the act prints and how far it is
/// as it runs.
pub trait VendorAppsPort {
    /// Lists all known vendor-app recipes and which are installed, with versions.
    fn list(&self) -> Result<VendorAppList, ActionError>;

    /// Shows one vendor app's recipe details, TOML, installed state, and root
    /// acts, and its latest release where that is asked for.
    fn show(&self, args: &VendorAppsShowArgs) -> Result<VendorAppDetails, ActionError>;

    /// How the app is named to people, as [`label`] has it.
    fn label(&self, name: &str) -> String;

    /// What the app of this recipe is. None where there is no recipe to say.
    fn kind(&self, name: &str) -> Option<AppKind>;

    /// Whether the app is installed.
    fn is_installed(&self, name: &str) -> bool;

    /// The Void packages noted as installed for the app, which a removal of it
    /// considers. None where the note cannot be read, since a removal then
    /// takes none.
    fn packages_added(&self, name: &str) -> Vec<String>;

    /// Drops from what is noted for every app the `chosen` packages, which
    /// were just installed by name, with or without a version, and each that is
    /// no longer installed. A package the person installed by name is then
    /// theirs, and stays when the app goes.
    fn settle_packages(&self, chosen: &[String]) -> Result<(), ActionError>;

    /// Validates and saves a person's recipe in `~/.config/crowbaros/recipes/<name>.toml`.
    fn save(&self, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError>;

    /// Removes the person's own recipe of an app that is not installed, with
    /// its icon.
    fn discard(&self, name: &str) -> Result<VendorAppDiscardResult, ActionError>;

    /// Installs an app by recipe name. A release is downloaded and checked
    /// before anything is asked for or changed. For an app of Void's packages
    /// that is installed already, whatever is left of its setup is done.
    fn install(
        &self,
        root_helper_socket: &Path,
        args: &VendorAppsInstallArgs,
        on: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError>;

    /// Installs a website that has no recipe as an app, and saves its recipe
    /// among the person's own.
    fn add_website(
        &self,
        args: &VendorAppsAddWebsiteArgs,
        on: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError>;

    /// Installs a website as the person was shown it, and asks its site for
    /// nothing.
    fn add_shown_website(
        &self,
        shown: &ShownWebsite<'_>,
        on: OnProgress<'_>,
    ) -> Result<VendorAppInstallResult, ActionError>;

    /// Removes an installed vendor app.
    fn remove(
        &self,
        root_helper_socket: &Path,
        args: &VendorAppsRemoveArgs,
        on: OnProgress<'_>,
    ) -> Result<VendorAppRemoveResult, ActionError>;

    /// Whether the step after an installed app's install is done, and with
    /// `begin` the address it goes on at.
    fn next(&self, args: &VendorAppsNextArgs) -> Result<VendorAppNextResult, ActionError>;

    /// Updates installed vendor apps, or the named ones.
    fn update(
        &self,
        root_helper_socket: &Path,
        names: &[String],
        on: OnProgress<'_>,
    ) -> Result<VendorAppUpdateResult, ActionError>;

    /// Looks up the latest release of installed vendor apps, or the named
    /// ones, as `update` would, and installs nothing.
    fn check(&self, names: &[String]) -> Result<VendorAppCheckResult, ActionError>;

    /// Looks up every installed app's latest release and readies the update
    /// of each that has a newer one, changing nothing.
    fn plan_updates(&self, on: OnProgress<'_>) -> Result<Box<dyn PlannedUpdates + '_>, ActionError>;
}

/// An installed app whose newer release can be put in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedApp {
    pub name: String,
    /// How it is named to people, as [`label`] has it.
    pub label: String,
    /// The version the installed app reports.
    pub from: Option<String>,
    pub release: String,
    /// The bytes to download, where the release says them.
    pub download: Option<u64>,
    /// The Void packages the release needs that are not installed.
    pub packages: Vec<String>,
}

/// An app's newer release in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PutInPlace {
    pub item: VendorAppUpdateItem,
    /// Its own processes that still run the version before.
    pub still_running: Vec<VendorAppProcess>,
}

/// The updates [`VendorAppsPort::plan_updates`] readied. Their caller has
/// each app's Void packages installed, then has it fetched and put in place.
pub trait PlannedUpdates: Sync {
    fn apps(&self) -> &[PlannedApp];

    /// Whether any vendor said what its latest release is, newer than the
    /// installed one or not.
    fn reached_a_vendor(&self) -> bool;

    /// The apps whose vendor was out of reach, whose newer release cannot be
    /// used, or that no update takes.
    fn missed(&self) -> &[VendorAppCheckItem];

    /// The apps with a newer release that
    /// [an update of everything leaves out](VendorAppCheckItem::is_updated_alone).
    fn alone(&self) -> &[VendorAppCheckItem];

    /// Notes the [`packages`](PlannedApp::packages) of the app at `app` in
    /// [`Self::apps`], as the root helper begins to install them. An act that
    /// ends before that leaves no note.
    fn note_packages(&self, app: usize) -> Result<(), ActionError>;

    /// Keeps which of the packages noted are installed, once that act is
    /// over, however it ended. Removing an app takes those kept for it.
    fn settle_packages(&self) -> Result<(), ActionError>;

    /// Downloads the release of the app at `app` in [`Self::apps`] and checks
    /// it against its published checksum. Nothing is put in place. Once
    /// `given_up` is true it soon ends with an error, even while the vendor
    /// says nothing.
    fn fetch(&self, app: usize, on: OnProgress<'_>, given_up: &(dyn Fn() -> bool + Sync)) -> Result<(), ActionError>;

    /// Puts the release [`Self::fetch`] downloaded in place.
    fn put(&self, app: usize, on: OnProgress<'_>) -> Result<PutInPlace, ActionError>;

    /// Those of `packages` that an installed app uses, as its files are now,
    /// that are noted as installed for an app, or that an install under way
    /// needs. What cannot be read may name any of them, so it is an error.
    fn uses(&self, packages: &BTreeMap<String, PackageFiles>) -> Result<BTreeSet<String>, ActionError>;
}
