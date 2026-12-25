// SPDX-License-Identifier: MIT
//! Which Void packages can go together: those named, less any that stays or
//! that something which stays needs.

#[cfg(test)]
mod tests;

use super::xbps::{answer_of, split_pkgver};
use super::{XBPS_QUERY_NAME, is_valid_xbps_package_name};
use crate::error::ActionError;
use crowbar_ipc::package_use::PackageFiles;
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::process::Command;

/// The packages the image build installs by name, one a line. They are part
/// of CrowbarOS, so nothing removes them with an app.
pub const BASE_PACKAGES: &str = "/usr/share/crowbaros/base-packages";

fn base_packages_file() -> PathBuf {
    #[cfg(feature = "test-support")]
    if let Some(stand_in) = std::env::var_os("CROWBAR_TEST_BASE_PACKAGES") {
        return stand_in.into();
    }
    BASE_PACKAGES.into()
}

/// The names in [`BASE_PACKAGES`].
pub fn base_packages() -> Result<BTreeSet<String>, ActionError> {
    let file = base_packages_file();
    let text = std::fs::read_to_string(&file)
        .map_err(|e| ActionError::unavailable(format!("Cannot read {}: {e}", file.display())))?;
    let names: BTreeSet<String> = text.split_whitespace().map(str::to_string).collect();
    if names.is_empty() || !names.iter().all(|name| is_valid_xbps_package_name(name)) {
        return Err(ActionError::corrupt_state(format!(
            "{} is not a list of packages.",
            file.display()
        )));
    }
    Ok(names)
}

/// The installed packages that need `package`, itself or by what it
/// provides: `xbps-query -X`.
pub fn needed_by(package: &str) -> Result<Vec<String>, ActionError> {
    let mut command = Command::new(XBPS_QUERY_NAME);
    command.args(["-X", package]).env("LC_ALL", "C");
    parse_needed_by(&answer_of(command, &format!("{XBPS_QUERY_NAME} -X"))?)
}

fn parse_needed_by(text: &str) -> Result<Vec<String>, ActionError> {
    text.split_whitespace()
        .map(|id| split_pkgver(id).map(|(name, _)| name.to_string()))
        .collect()
}

/// The path of every file an installed package has: `xbps-query -f`.
pub fn files_of(package: &str) -> Result<Vec<PathBuf>, ActionError> {
    let mut command = Command::new(XBPS_QUERY_NAME);
    command.args(["-f", package]).env("LC_ALL", "C");
    let listed = answer_of(command, &format!("{XBPS_QUERY_NAME} -f"))?;
    Ok(PackageFiles::parse(&listed, "").paths().map(PathBuf::from).collect())
}

/// The most of `candidates` that can be removed together: none that `stays`
/// takes, and none that a package outside the answer needs, by `needed_by`.
pub fn removable(
    candidates: impl IntoIterator<Item = String>,
    stays: impl Fn(&str) -> bool,
    needed_by: impl Fn(&str) -> Result<Vec<String>, ActionError>,
) -> Result<BTreeSet<String>, ActionError> {
    let mut needs: Vec<(String, Vec<String>)> = candidates
        .into_iter()
        .filter(|name| !stays(name))
        .map(|name| needed_by(&name).map(|by| (name, by)))
        .collect::<Result<_, _>>()?;
    loop {
        let going: BTreeSet<String> = needs.iter().map(|(name, _)| name.clone()).collect();
        let before = needs.len();
        needs.retain(|(_, by)| by.iter().all(|name| going.contains(name)));
        if needs.len() == before {
            return Ok(going);
        }
    }
}
