// SPDX-License-Identifier: MIT
//! Vendor app OS actions (`vendor-apps list`, `vendor-apps show`,
//! `vendor-apps save`, `vendor-apps install`, `vendor-apps remove`,
//! `vendor-apps update`): their arguments and answers, the recipe a person
//! or the Agent saves, and the port the actions are carried out through.
//!
//! Nothing here downloads, checks, or unpacks. The engine that does is the
//! `crowbar-vendor-apps` crate, which implements [`VendorAppsPort`].

pub mod recipe;

use crate::error::ActionError;
use crowbar_ipc::root_helper::OutputStream;
use recipe::{Recipe, RootCommand};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Empty arguments object for `vendor-apps list`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsListArgs {}

/// Arguments for `vendor-apps show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsShowArgs {
    pub name: String,
}

/// Arguments for `vendor-apps save`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSaveArgs {
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recipe: Option<Recipe>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub toml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub check_release: Option<bool>,
}

/// Arguments for `vendor-apps install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsInstallArgs {
    pub name: String,
}

/// Arguments for `vendor-apps remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsRemoveArgs {
    pub name: String,
}

/// Arguments for `vendor-apps update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppsUpdateArgs {
    #[serde(default)]
    pub names: Vec<String>,
}

/// One vendor app entry returned by `vendor-apps list`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppSummary {
    pub name: String,
    pub description: String,
    pub format: Option<String>,
    pub updates_itself: Option<bool>,
    pub needs_root: bool,
    pub source: String,
    pub replaces_shipped: bool,
    pub recipe_path: Option<String>,
    pub origin: Option<String>,
    pub installed: bool,
    pub version: Option<String>,
    pub version_error: Option<String>,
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
    pub description: String,
    pub format: Option<String>,
    pub updates_itself: Option<bool>,
    pub needs_root: bool,
    pub source: String,
    pub replaces_shipped: bool,
    pub recipe_path: Option<String>,
    pub toml: Option<String>,
    pub origin: Option<String>,
    pub installed: bool,
    pub version: Option<String>,
    pub version_error: Option<String>,
    pub installed_path: Option<String>,
    pub links: BTreeMap<String, String>,
    pub creates: Vec<String>,
    pub root_packages: Vec<String>,
    pub root_install: Vec<RootCommand>,
    pub root_remove: Vec<RootCommand>,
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
    pub origin: String,
    pub release: String,
    pub asset: String,
    pub sha256: String,
    pub sha512: String,
    pub installed_path: String,
    pub version: Option<String>,
    pub links: Vec<String>,
    pub desktop_entries: Vec<String>,
    pub root_acts_ran: usize,
}

/// Result returned by `vendor-apps remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VendorAppRemoveResult {
    pub name: String,
    pub removed_path: String,
    pub removed_links: Vec<String>,
    pub removed_creates: Vec<String>,
    pub removed_desktop_files: usize,
    pub root_acts_ran: usize,
    /// The app's own processes still running once it is removed: each one
    /// whose program is in the app's folder or in what the app keeps.
    pub still_running: Vec<VendorAppProcess>,
    /// What the app keeps of its own in the home, and left there.
    pub kept: Vec<VendorAppKept>,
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

/// What carries out the six `vendor-apps` actions. The engine in
/// `crowbar-vendor-apps` implements it, and a program that can install hands
/// that engine to [`crate::dispatch::DispatchContext`].
///
/// An act that needs root sends its root acts to Base's root helper at
/// `root_helper_socket`, and `on_output` takes what the act prints as it
/// runs.
pub trait VendorAppsPort {
    /// Lists all known vendor-app recipes and which are installed, with versions.
    fn list(&self) -> Result<VendorAppList, ActionError>;

    /// Shows one vendor app's recipe details, TOML, installed state, and root acts.
    fn show(&self, name: &str) -> Result<VendorAppDetails, ActionError>;

    /// Validates and saves a person's recipe in `~/.config/crowbaros/recipes/<name>.toml`.
    fn save(&self, args: &VendorAppSaveArgs) -> Result<VendorAppSaveResult, ActionError>;

    /// Installs a vendor app by recipe name.
    fn install(
        &self,
        root_helper_socket: &Path,
        name: &str,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<VendorAppInstallResult, ActionError>;

    /// Removes an installed vendor app.
    fn remove(
        &self,
        root_helper_socket: &Path,
        name: &str,
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<VendorAppRemoveResult, ActionError>;

    /// Updates installed vendor apps, or the named ones.
    fn update(
        &self,
        root_helper_socket: &Path,
        names: &[String],
        on_output: &mut dyn FnMut(OutputStream, &str),
    ) -> Result<VendorAppUpdateResult, ActionError>;
}
