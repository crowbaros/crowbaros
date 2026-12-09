// SPDX-License-Identifier: MIT
pub mod transactions;
use crowbar_actions::software::{self, InventoryPackage, PackageState};
use std::process::{Command, Output};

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

fn inventory_command(flag: &str) -> Command {
    let mut command = Command::new("xbps-query");
    command.arg(flag).env("LC_ALL", "C");
    command
}

fn could_not_run(flag: &str, e: &std::io::Error) -> String {
    format!("Could not run xbps-query {flag}: {e}")
}

fn query_failed(flag: &str, out: &Output) -> String {
    format!(
        "xbps-query {flag} failed ({}). {}",
        out.status,
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

fn invalid_text(flag: &str) -> String {
    format!("xbps-query {flag} returned invalid text")
}

fn query(flag: &str) -> Result<String, String> {
    let out = inventory_command(flag).output().map_err(|e| could_not_run(flag, &e))?;
    if !out.status.success() {
        return Err(query_failed(flag, &out));
    }
    String::from_utf8(out.stdout).map_err(|_| invalid_text(flag))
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
    fn the_inventory_is_asked_of_xbps_query_from_the_path_in_the_c_locale() {
        for flag in ["-l", "-m"] {
            let command = inventory_command(flag);
            assert_eq!(command.get_program(), "xbps-query");
            assert_eq!(command.get_args().collect::<Vec<_>>(), [flag]);
            assert_eq!(
                command.get_envs().collect::<Vec<_>>(),
                [(std::ffi::OsStr::new("LC_ALL"), Some(std::ffi::OsStr::new("C")))]
            );
        }
    }

    #[test]
    fn a_query_that_fails_is_told_to_the_person_in_these_words() {
        use std::os::unix::process::ExitStatusExt;
        use std::process::ExitStatus;

        let ended = |status: i32, stderr: &[u8]| Output {
            status: ExitStatus::from_raw(status),
            stdout: Vec::new(),
            stderr: stderr.to_vec(),
        };
        let missing = std::io::Error::from(std::io::ErrorKind::NotFound);
        assert_eq!(
            could_not_run("-l", &missing),
            "Could not run xbps-query -l: entity not found"
        );
        assert_eq!(
            could_not_run("-m", &std::io::Error::other("no room")),
            "Could not run xbps-query -m: no room"
        );
        assert_eq!(
            query_failed("-l", &ended(1 << 8, b"  ERROR: pkgdb is locked\n")),
            "xbps-query -l failed (exit status: 1). ERROR: pkgdb is locked"
        );
        assert_eq!(
            query_failed("-m", &ended(9, b"")),
            "xbps-query -m failed (signal: 9 (SIGKILL)). "
        );
        assert_eq!(invalid_text("-l"), "xbps-query -l returned invalid text");
        assert_eq!(invalid_text("-m"), "xbps-query -m returned invalid text");
    }

    #[test]
    fn distinguishes_an_empty_database_from_unrecognized_output() {
        assert!(parse_inventory("", "").unwrap().is_empty());
        for bad in ["unexpected", "ii no_version", "XX base-1_1"] {
            assert!(parse_inventory(bad, "").is_err());
        }
    }
}
