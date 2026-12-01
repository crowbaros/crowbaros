// SPDX-License-Identifier: MIT
pub mod transactions;
use std::{collections::HashSet, process::Command};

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

fn parse_inventory(list: &str, manual: &str) -> Result<Vec<Package>, String> {
    let manual: HashSet<_> = manual.split_whitespace().collect();
    let mut packages = Vec::new();
    for line in list.lines().map(str::trim).filter(|s| !s.is_empty()) {
        let (status, rest) = line
            .split_once(char::is_whitespace)
            .ok_or("Missing XBPS package identifier")?;
        let rest = rest.trim_start();
        let (id, description) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        let (name, version) = id
            .rsplit_once('-')
            .filter(|(n, v)| !n.is_empty() && !v.is_empty())
            .ok_or("Invalid XBPS package identifier")?;
        let description = description.trim_start();
        let state = match status {
            "ii" => "Installed",
            "uu" => "Unconfigured",
            "hr" => "Half-removed",
            "??" => "Unknown state",
            _ => return Err(format!("Unexpected XBPS package state {status}")),
        };
        packages.push(Package {
            name: name.into(),
            version: version.into(),
            description: description.into(),
            state,
            manual: manual.contains(id),
            search_text: format!("{id} {description}").to_lowercase(),
        });
    }
    Ok(packages)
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
