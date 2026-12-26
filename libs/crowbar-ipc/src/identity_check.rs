// SPDX-License-Identifier: MIT
//! The socket between the identity service, `crowbar-identity`, and Base's
//! unlock helper: one line of JSON in and one line out ([`crate::line`]).
//!
//! An app such as 1Password asks the system whether the person is at the
//! machine. The identity service hears it on the system bus and asks the
//! unlock helper with a [`CheckRequest`]. The helper has Fulcrum ask for the
//! person's password, and answers with a [`CheckReply`] once they gave it or
//! would not. The password never reaches the identity service.
//!
//! [`Action`] is every check there is. Each belongs to one program, and both
//! ends take the list from here.

use serde::{Deserialize, Serialize};
use std::fs::Metadata;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path};

/// Where the unlock helper listens for the identity service.
pub const SOCKET: &str = "/run/crowbar-identity/socket";

/// The account the identity service runs as, the only one the helper answers
/// at [`SOCKET`].
pub const ACCOUNT: &str = "crowbar-identity";

/// The most characters of a request's words that are passed on.
pub const MAX_SAYS: usize = 300;

/// What an app can have the person's identity checked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Action {
    /// 1Password unlocks.
    #[serde(rename = "com.1password.1Password.unlock")]
    OnePasswordUnlock,
    /// 1Password lets its command line at the person's passwords.
    #[serde(rename = "com.1password.1Password.authorizeCLI")]
    OnePasswordCommandLine,
    /// 1Password lets a program use one of the person's SSH keys.
    #[serde(rename = "com.1password.1Password.authorizeSshAgent")]
    OnePasswordSshAgent,
}

impl Action {
    /// Every action.
    pub const ALL: [Self; 3] = [
        Self::OnePasswordUnlock,
        Self::OnePasswordCommandLine,
        Self::OnePasswordSshAgent,
    ];

    /// The name the app asks for it by.
    pub fn id(self) -> &'static str {
        match self {
            Self::OnePasswordUnlock => "com.1password.1Password.unlock",
            Self::OnePasswordCommandLine => "com.1password.1Password.authorizeCLI",
            Self::OnePasswordSshAgent => "com.1password.1Password.authorizeSshAgent",
        }
    }

    /// The action of this name.
    pub fn named(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|action| action.id() == id)
    }

    /// The app, as the person knows it.
    pub fn app(self) -> &'static str {
        "1Password"
    }

    /// The one program that may ask for it.
    pub fn program(self) -> &'static Path {
        Path::new("/opt/1Password/1password")
    }

    /// What a yes allows, for the person to read.
    pub fn sentence(self) -> &'static str {
        match self {
            Self::OnePasswordUnlock => "This unlocks 1Password. It changes nothing on this machine.",
            Self::OnePasswordCommandLine => {
                "This lets the 1Password command line use your passwords. It changes nothing on this machine."
            }
            Self::OnePasswordSshAgent => {
                "This lets a program use an SSH key kept in 1Password. It changes nothing on this machine."
            }
        }
    }
}

/// What the identity service asks: that the person is asked for `action`,
/// for the process that asked.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CheckRequest {
    pub action: Action,
    /// The process that asked, whose program the helper reads for itself.
    pub pid: u32,
    /// The words that came with the request. Another program can have chosen
    /// them, so they are never shown as the app's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub says: Option<String>,
}

/// The helper's answer.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "kebab-case")]
pub enum CheckReply {
    /// The person gave their password.
    Passed,
    /// The person would not, or the desktop locked first.
    Cancelled,
    /// They were not asked, or the program that asked went away.
    Refused,
}

/// Whether the program that `action` belongs to is installed as only root
/// can have installed it: a regular file, reached through folders and no
/// links, each of them root's and none writable by another account.
pub fn is_installed(action: Action) -> bool {
    installed_program(action.program()).is_some()
}

/// The program's own file, where [`is_installed`] holds for it.
pub fn installed_program(program: &Path) -> Option<Metadata> {
    held_by(Path::new("/"), program.strip_prefix("/").ok()?, 0)
}

fn held_by(top: &Path, below: &Path, owner: u32) -> Option<Metadata> {
    let is_owners = |found: &Metadata| found.uid() == owner && found.mode() & 0o022 == 0;
    let mut path = top.to_path_buf();
    let mut found = path.symlink_metadata().ok()?;
    for component in below.components() {
        let Component::Normal(name) = component else {
            return None;
        };
        if !(found.is_dir() && is_owners(&found)) {
            return None;
        }
        path.push(name);
        found = path.symlink_metadata().ok()?;
    }
    (found.is_file() && is_owners(&found)).then_some(found)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;
    use serde_json::json;
    use std::fs::{Permissions, create_dir, set_permissions, write};
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn an_action_has_one_name_on_the_bus_and_on_the_socket() {
        for action in Action::ALL {
            assert_eq!(serde_json::to_value(action).unwrap(), json!(action.id()));
            assert_eq!(Action::named(action.id()), Some(action));
        }
        assert_eq!(Action::named("org.freedesktop.policykit.exec"), None);
        assert_eq!(Action::named(""), None);
    }

    #[test]
    fn the_request_and_the_replies_are_written_as_both_ends_read_them() {
        let request = CheckRequest {
            action: Action::OnePasswordUnlock,
            pid: 812,
            says: None,
        };
        let written = json!({"action": "com.1password.1Password.unlock", "pid": 812});
        assert_eq!(serde_json::to_value(&request).unwrap(), written);
        assert_eq!(serde_json::from_value::<CheckRequest>(written).unwrap(), request);
        for (reply, word) in [
            (CheckReply::Passed, "passed"),
            (CheckReply::Cancelled, "cancelled"),
            (CheckReply::Refused, "refused"),
        ] {
            let written = json!({ "answer": word });
            assert_eq!(serde_json::to_value(reply).unwrap(), written);
            assert_eq!(serde_json::from_value::<CheckReply>(written).unwrap(), reply);
        }
        for wrong in [
            json!({"action": "org.freedesktop.policykit.exec", "pid": 812}),
            json!({"action": "com.1password.1Password.unlock", "pid": 812, "password": "crowbar"}),
            json!({"action": "com.1password.1Password.unlock"}),
        ] {
            assert!(serde_json::from_value::<CheckRequest>(wrong).is_err());
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]
        #[test]
        fn only_a_file_no_other_account_could_have_put_there_is_a_program(
            modes in proptest::array::uniform3(0_u32..0o1000),
            link in proptest::option::of(0_usize..3),
            ours in any::<bool>(),
        ) {
            let dir = tempfile::TempDir::new().unwrap();
            let top = dir.path().join("top");
            create_dir(&top).unwrap();
            set_permissions(&top, Permissions::from_mode(0o755)).unwrap();
            let steps = [top.join("opt"), top.join("opt/App"), top.join("opt/App/app")];
            for (index, step) in steps.iter().enumerate() {
                let real = if link == Some(index) { dir.path().join(format!("real{index}")) } else { step.clone() };
                if index == 2 { write(&real, "").unwrap() } else { create_dir(&real).unwrap() }
                if link == Some(index) { symlink(&real, step).unwrap() }
            }
            for (step, mode) in steps.iter().zip(modes).rev() {
                let folders_open = if step.ends_with("app") { mode } else { mode | 0o700 };
                set_permissions(step, Permissions::from_mode(folders_open)).unwrap();
            }
            let owner = if ours { crate::current_euid() } else { crate::current_euid() + 1 };
            let safe = ours && link.is_none() && modes.iter().all(|mode| mode & 0o022 == 0);
            prop_assert_eq!(held_by(&top, Path::new("opt/App/app"), owner).is_some(), safe);
            prop_assert!(held_by(&top, Path::new("opt/App"), owner).is_none());
            prop_assert!(held_by(&top, Path::new("opt/../opt/App/app"), owner).is_none());
        }
    }
}
