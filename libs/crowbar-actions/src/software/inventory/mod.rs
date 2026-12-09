// SPDX-License-Identifier: MIT
//! The reader of what XBPS prints of the installed packages: every row of
//! `xbps-query -l`, joined with the packages `xbps-query -m` names as
//! installed by hand.
//!
//! [`InventoryQuery`] builds the command that prints each, and
//! [`parse_inventory`] reads the two texts. Nothing here runs a process.

#[cfg(test)]
mod tests;

use super::XBPS_QUERY_NAME;
use crate::error::ActionError;
use std::collections::HashSet;
use std::fmt;
use std::process::Command;

/// A question XBPS is asked of the installed packages, whose answer
/// [`parse_inventory`] reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InventoryQuery {
    /// Every installed package: `xbps-query -l`.
    Installed,
    /// The packages installed by hand: `xbps-query -m`.
    InstalledByHand,
}

impl InventoryQuery {
    const fn option(self) -> &'static str {
        match self {
            Self::Installed => "-l",
            Self::InstalledByHand => "-m",
        }
    }

    /// The command that asks it, for the caller to run: [`XBPS_QUERY_NAME`]
    /// as `PATH` finds it, with the query's one option, in the C locale.
    pub fn command(self) -> Command {
        let mut command = Command::new(XBPS_QUERY_NAME);
        command.arg(self.option()).env("LC_ALL", "C");
        command
    }
}

/// The command as a person would type it, such as `xbps-query -l`.
impl fmt::Display for InventoryQuery {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{XBPS_QUERY_NAME} {}", self.option())
    }
}

/// What XBPS says of an installed package, by the code that opens its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PackageState {
    /// `ii`
    Installed,
    /// `uu`
    Unconfigured,
    /// `hr`
    HalfRemoved,
    /// `??`
    Unknown,
}

impl PackageState {
    fn from_code(code: &str) -> Option<Self> {
        match code {
            "ii" => Some(Self::Installed),
            "uu" => Some(Self::Unconfigured),
            "hr" => Some(Self::HalfRemoved),
            "??" => Some(Self::Unknown),
            _ => None,
        }
    }
}

/// One row of the inventory.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InventoryPackage {
    /// The identifier up to its last hyphen.
    pub name: String,
    /// The identifier past its last hyphen.
    pub version: String,
    pub description: String,
    pub state: PackageState,
    /// Whether `xbps-query -m` names the row's identifier.
    pub manual: bool,
}

/// Reads the text of `xbps-query -l` (`list`) and of `xbps-query -m`
/// (`manual`) into one row per installed package, in the order of `list`.
///
/// A name is whatever stands before the identifier's last hyphen: unlike
/// [`parse_installed`](super::parse_installed), it is held to no rule but
/// that it is not empty.
pub fn parse_inventory(list: &str, manual: &str) -> Result<Vec<InventoryPackage>, ActionError> {
    let manual: HashSet<_> = manual.split_whitespace().collect();
    let mut packages = Vec::new();
    for line in list.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (status, rest) = line
            .split_once(char::is_whitespace)
            .ok_or_else(|| ActionError::corrupt_state("Missing XBPS package identifier"))?;
        let rest = rest.trim_start();
        let (id, description) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let (name, version) = id
            .rsplit_once('-')
            .filter(|(n, v)| !n.is_empty() && !v.is_empty())
            .ok_or_else(|| ActionError::corrupt_state("Invalid XBPS package identifier"))?;
        let description = description.trim_start();
        let state = PackageState::from_code(status)
            .ok_or_else(|| ActionError::corrupt_state(format!("Unexpected XBPS package state {status}")))?;
        packages.push(InventoryPackage {
            name: name.into(),
            version: version.into(),
            description: description.into(),
            state,
            manual: manual.contains(id),
        });
    }
    Ok(packages)
}
