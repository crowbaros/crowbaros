use std::collections::BTreeSet;

use crowbar_ipc::root_helper::{is_valid_service_name, is_valid_xbps_package_name, kept_up_service};
use serde::{Deserialize, Serialize};

use super::app::check_line;
use super::model::{Removal, RootCommand, check_root_command};

/// Stands for the person's login name in a command of `void.setup` and
/// `void.undo`.
pub const PERSON: &str = "{person}";
const MAX_PACKAGES: usize = 16;
const MAX_SERVICES: usize = 4;
const MAX_COMMANDS: usize = 4;
const MAX_STAYS: usize = 120;

/// An app in Void's packages, and the setup that is part of having it: the
/// `[void]` table of its recipe, with the recipe's `[remove]`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoidApp {
    /// The packages, the app itself first.
    pub packages: Vec<String>,
    /// The ID of the launcher entry the packages install. None for a tool or a
    /// service with no window.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub entry: Option<String>,
    /// The runit services to turn on, once the packages are there.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
    /// One sentence that says what a removal leaves on the machine outside the
    /// home.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stays: Option<String>,
    /// Root commands to run once the services are on. Running one again does
    /// no harm.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub setup: Vec<RootCommand>,
    /// Root commands that undo `setup`, run first when the app is removed.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub undo: Vec<RootCommand>,
    /// What the app keeps of its own in the home.
    #[serde(skip)]
    pub removal: Option<Removal>,
}

impl VoidApp {
    /// The package that is the app itself.
    pub fn package(&self) -> &str {
        self.packages.first().map_or("", String::as_str)
    }

    pub(super) fn check(&self) -> Result<(), String> {
        check_names(
            "packages",
            &self.packages,
            MAX_PACKAGES,
            is_valid_xbps_package_name,
            "Void package",
        )?;
        if self.packages.is_empty() {
            return Err("`void.packages` names no package".into());
        }
        if let Some(entry) = &self.entry
            && !crate::apps::valid_id(entry)
        {
            return Err(format!(
                "`void.entry`: {entry:?} is not a launcher entry's ID, such as `firefox.desktop`"
            ));
        }
        check_names(
            "services",
            &self.services,
            MAX_SERVICES,
            is_valid_service_name,
            "service",
        )?;
        if let Some((name, what)) = self
            .services
            .iter()
            .find_map(|name| Some((name, kept_up_service(name)?)))
        {
            return Err(format!(
                "`void.services` names `{name}`, which Base keeps up: it is {what}"
            ));
        }
        if let Some(stays) = &self.stays {
            check_line("void.stays", stays, MAX_STAYS)?;
        }
        for (key, commands) in [("setup", &self.setup), ("undo", &self.undo)] {
            if commands.len() > MAX_COMMANDS {
                return Err(format!("`void.{key}` has more than {MAX_COMMANDS} commands"));
            }
            for (i, command) in commands.iter().enumerate() {
                let refused = |e: &str| format!("`void.{key}[{i}]`: {e}");
                check_root_command(command).map_err(|e| refused(&e))?;
                if command.argv.iter().any(|word| word.contains("{version}")) {
                    return Err(refused("`{version}` is a download's, and there is none here"));
                }
                if command.argv[0].contains(PERSON) {
                    return Err(refused(&format!("`argv[0]` must not substitute `{PERSON}`")));
                }
            }
        }
        if let Some(removal) = &self.removal {
            if !removal.before.is_empty() {
                return Err("`remove.before` is for a download, and `[void]` has `void.undo`".into());
            }
            removal.check(&[])?;
        }
        Ok(())
    }
}

impl RootCommand {
    /// The command for the person whose login name is `login`.
    pub fn for_person(&self, login: &str) -> Self {
        Self {
            argv: self.argv.iter().map(|word| word.replace(PERSON, login)).collect(),
            cwd: self.cwd.clone(),
        }
    }
}

fn check_names(
    key: &str,
    names: &[String],
    most: usize,
    is_valid: impl Fn(&str) -> bool,
    what: &str,
) -> Result<(), String> {
    if names.len() > most {
        return Err(format!("`void.{key}` has more than {most} names"));
    }
    let mut seen = BTreeSet::new();
    for name in names {
        if !is_valid(name) {
            return Err(format!("`void.{key}`: {name:?} is not a {what}'s name"));
        }
        if !seen.insert(name) {
            return Err(format!("`void.{key}` names `{name}` twice"));
        }
    }
    Ok(())
}
