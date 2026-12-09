// SPDX-License-Identifier: MIT
pub mod transactions;
use crowbar_actions::software::{self, InventoryPackage, PackageState};
use std::process::Command;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Filter {
    All,
    Manual,
    Dependencies,
}

impl Filter {
    pub fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Manual => "Manual",
            Self::Dependencies => "Dependencies",
        }
    }
}

#[derive(Debug)]
pub struct Package {
    pub name: String,
    pub version: String,
    pub description: String,
    pub state: &'static str,
    pub manual: bool,
    search_text: String,
}

impl Package {
    pub fn matches(&self, filter: Filter, lowercase_query: &str) -> bool {
        (filter == Filter::All || self.manual == (filter == Filter::Manual))
            && self.search_text.contains(lowercase_query)
    }
}

impl From<InventoryPackage> for Package {
    fn from(row: InventoryPackage) -> Self {
        let search_text = format!("{}-{} {}", row.name, row.version, row.description).to_lowercase();
        Self {
            name: row.name,
            version: row.version,
            description: row.description,
            state: match row.state {
                PackageState::Installed => "Installed",
                PackageState::Unconfigured => "Unconfigured",
                PackageState::HalfRemoved => "Half-removed",
                PackageState::Unknown => "Unknown state",
            },
            manual: row.manual,
            search_text,
        }
    }
}

fn parse_inventory(list: &str, manual: &str) -> Result<Vec<Package>, String> {
    software::parse_inventory(list, manual)
        .map(|rows| rows.into_iter().map(Package::from).collect())
        .map_err(|e| e.message)
}

fn query(flag: &str) -> Result<String, String> {
    let out = Command::new("xbps-query")
        .arg(flag)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| format!("Could not run xbps-query {flag}: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "xbps-query {flag} failed ({}). {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    String::from_utf8(out.stdout).map_err(|_| format!("xbps-query {flag} returned invalid text"))
}

pub fn installed() -> Result<Vec<Package>, String> {
    parse_inventory(&query("-l")?, &query("-m")?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn installed_packages_keep_versions_descriptions_reasons_and_partial_states() {
        let rows = parse_inventory(
            "ii base-minimal-0.3_3   Base system\nuu zip-3.0_6\nhr old-1_1 Old tool\n?? test-2_1 Test\n",
            "base-minimal-0.3_3\n",
        )
        .unwrap();
        assert_eq!(
            (&*rows[0].name, &*rows[0].version, &*rows[0].description),
            ("base-minimal", "0.3_3", "Base system")
        );
        assert!(rows[0].matches(Filter::Manual, "system"));
        assert!(!rows[0].matches(Filter::Dependencies, ""));
        assert!(rows[1].matches(Filter::Dependencies, "zip"));
        assert!(!rows[1].matches(Filter::All, "base"));
        assert_eq!(
            [rows[0].state, rows[1].state, rows[2].state, rows[3].state],
            ["Installed", "Unconfigured", "Half-removed", "Unknown state"]
        );
    }

    #[test]
    fn distinguishes_an_empty_database_from_unrecognized_output() {
        assert!(parse_inventory("", "").unwrap().is_empty());
        for bad in ["unexpected", "ii no_version", "XX base-1_1"] {
            assert!(parse_inventory(bad, "").is_err());
        }
    }
}
