// SPDX-License-Identifier: MIT
//! Void package OS actions (`software search`, `software show`,
//! `software install`, `software remove`, `software update`).

pub mod app_job;
mod install;
mod inventory;
pub mod links;
mod output;
mod preview;
mod removal;
#[cfg(test)]
mod tests;
pub mod updates;
mod xbps;

pub use install::{install, install_at};
use inventory::InventoryQuery;
pub use inventory::{InventoryPackage, PackageState, parse_inventory};
pub use preview::{
    PACKAGE_DATABASE, PendingPackage, XBPS_INSTALL, XBPS_INSTALL_NAME, pending_install, pending_updates, plan_install,
};
pub use removal::{BASE_PACKAGES, base_packages, files_of, needed_by, removable};
pub use xbps::{
    Carried, has_xbps_stderr_error, installed_versions, inventory, needs_index, needs_index_with, owner_of,
    parse_installed, parse_repos_need_index, parse_search, parse_show, remove_at, repositories_carry, search,
    search_with, show, show_with, split_package_identifier, unneeded_packages, update, update_at,
    validate_search_limit, xbps_query_path,
};

use crate::error::ActionError;
use crate::settings_store::deserialize_some;
use crate::vendor_apps::catalog::void_apps::PackagedApp;
pub use crowbar_ipc::root_helper::SoftwareResult;
use crowbar_ipc::root_helper::{MAX_PACKAGES_PER_ACT, is_valid_xbps_package_name};
use serde::{Deserialize, Serialize};

/// The name of Void's read-only XBPS package query tool, for a caller that
/// finds it on `PATH` or names it to the person.
pub const XBPS_QUERY_NAME: &str = "xbps-query";

/// Default path to Void's read-only XBPS package query tool.
pub const DEFAULT_XBPS_QUERY: &str = "/usr/bin/xbps-query";

/// Environment variable overriding [`DEFAULT_XBPS_QUERY`] (useful for tests).
pub const ENV_XBPS_QUERY: &str = "CROWBAR_XBPS_QUERY";

/// Default search result cap applied by `crowbar software search`.
pub const DEFAULT_SEARCH_LIMIT: usize = 200;

/// The bytes of JSON that `crowbar software search` keeps its result within
/// when it is given no limit, so that the Agent gets it whole: a harness cuts
/// the middle out of a tool's result of about 53 KB.
pub const DEFAULT_SEARCH_BYTES: usize = 45_000;

/// Maximum explicit `limit` accepted by `crowbar software search`.
pub const MAX_SEARCH_LIMIT: usize = 500;

/// Maximum character length of a `software search` query string.
pub const MAX_QUERY_CHARS: usize = 256;

/// What a partial search or package lookup leaves out.
pub const INCOMPLETE_RESULTS: &str = "A package repository didn't answer. Some packages or versions may be missing.";

/// Returns true if `selector` is a well-formed Void XBPS package name or
/// `<name>-<version>` selector (may include `~` in versions) that cannot be
/// parsed as an option.
pub fn is_valid_xbps_package_selector(selector: &str) -> bool {
    !selector.is_empty()
        && selector.len() <= 128
        && selector.as_bytes()[0].is_ascii_alphanumeric()
        && selector
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._+~-".contains(&b))
}

/// Arguments for `software search`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareSearchArgs {
    pub query: String,
    #[serde(
        default,
        skip_serializing_if = "Option::is_none",
        deserialize_with = "deserialize_some"
    )]
    pub limit: Option<usize>,
}

/// Arguments for `software show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareShowArgs {
    pub package: String,
}

/// One repository package matched by `software search`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareSearchHit {
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    /// The app a person knows the package by. It can be a small part of the
    /// package, so its name is shown beside `name`, never in its place. None
    /// for a package with no launcher entry, one newer than the names Base
    /// ships, or a collection that is named for none of its apps.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Box<PackagedApp>>,
    /// The names of the other apps in the package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_apps: Vec<String>,
}

/// Result returned by `software search`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareSearchResult {
    pub query: String,
    pub packages: Vec<SoftwareSearchHit>,
    pub total: usize,
    pub truncated: bool,
    /// Whether a repository did not answer, independent of the result limit.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
}

impl SoftwareSearchResult {
    /// Keeps the first packages that fit in `most` bytes of JSON.
    pub fn keep_within(&mut self, most: usize) -> Result<(), ActionError> {
        while self.bytes_of_json()? > most && self.packages.pop().is_some() {
            self.truncated = true;
        }
        Ok(())
    }

    fn bytes_of_json(&self) -> Result<usize, ActionError> {
        let json = serde_json::to_vec(self).map_err(|e| ActionError::internal(e.to_string()))?;
        Ok(json.len())
    }
}

/// Package metadata returned by `software show`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwarePackage {
    pub name: String,
    pub version: String,
    pub description: String,
    pub installed: bool,
    pub installed_version: Option<String>,
    pub installed_size: Option<String>,
    pub download_size: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub repository: Option<String>,
    pub architecture: Option<String>,
    /// Whether a repository did not answer during the lookup.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
    /// The app a person knows the package by, as in [`SoftwareSearchHit`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<Box<PackagedApp>>,
    /// The other apps in the package.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub other_apps: Vec<PackagedApp>,
}

/// Arguments for `software install`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareInstallArgs {
    pub packages: Vec<String>,
}

/// Arguments for `software remove`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareRemoveArgs {
    pub packages: Vec<String>,
}

/// Empty arguments object for `software update`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SoftwareUpdateArgs {}

pub(super) fn split_inventory_row(line: &str) -> Option<(&str, &str, &str)> {
    let (status, rest) = line.split_once(char::is_whitespace)?;
    let rest = rest.trim_start();
    let (id, description) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    Some((status, id, description.trim_start()))
}

pub(super) fn validate_packages(packages: &[String], action: &str) -> Result<(), ActionError> {
    if packages.is_empty() || packages.len() > MAX_PACKAGES_PER_ACT {
        return Err(ActionError::invalid_input(format!(
            "Action '{action}' takes between 1 and {MAX_PACKAGES_PER_ACT} package names."
        )));
    }
    for name in packages {
        if !is_valid_xbps_package_name(name) {
            return Err(ActionError::invalid_input(format!(
                "Invalid XBPS package name '{name}'."
            )));
        }
    }
    Ok(())
}
