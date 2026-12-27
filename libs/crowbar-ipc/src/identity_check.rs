// SPDX-License-Identifier: MIT
//! The socket between the identity service, `crowbar-identity`, and Base's
//! unlock helper: one line of JSON in, a [`Request`], and one line out
//! ([`crate::line`]).
//!
//! An app such as 1Password asks the system whether the person is at the
//! machine. The identity service hears it on the system bus and asks the
//! unlock helper with a [`CheckRequest`]. The helper has Fulcrum ask for the
//! person's password, and answers with a [`CheckReply`] once they gave it or
//! would not. The password never reaches the identity service.
//!
//! [`Action`] is every check there is. Each belongs to one program of an app
//! whose [system files](crate::root_helper::SystemFilesRule) root puts in
//! place, and both ends take the list from here. Whether that program is in
//! place only the unlock helper says ([`Offered`]).

use serde::{Deserialize, Serialize};
use std::path::Path;

/// Where the unlock helper listens for the identity service.
pub const SOCKET: &str = "/run/crowbar-identity/socket";

/// The account the identity service runs as, the only one the helper answers
/// at [`SOCKET`].
pub const ACCOUNT: &str = "crowbar-identity";

/// The most checks that wait for the person at once, the one they are asked
/// about among them.
pub const MOST_WAITING: usize = 8;

/// The longest reply the identity service reads, newline included. An
/// [`Offered`] with every [`Action`] fits.
pub const MAX_REPLY: usize = 4096;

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

    /// The app's system files, by the name of their rule.
    pub fn system_files(self) -> &'static str {
        "1password"
    }

    /// The one program that may ask for it, as a path in the folder of those
    /// files.
    pub fn program(self) -> &'static str {
        "1password"
    }

    /// Where that program is while the app is installed.
    pub fn place(self) -> &'static Path {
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

/// What the identity service sends.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Request {
    /// Has the person asked, and is answered with a [`CheckReply`].
    Check(CheckRequest),
    /// Asks which actions there are now, and is answered with an [`Offered`]
    /// at once.
    Offered,
}

/// The actions whose program root has in place now. No other has the person
/// asked.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Offered {
    pub actions: Vec<Action>,
}

/// The helper's answer to a check.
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

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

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
    fn a_reply_that_offers_every_action_is_read() {
        let mut reply = Vec::new();
        let actions = Action::ALL.to_vec();
        crate::line::write_json_line(&mut reply, &Offered { actions }).unwrap();
        assert!(reply.len() <= MAX_REPLY, "{} bytes", reply.len());
    }

    #[test]
    fn the_request_and_the_replies_are_written_as_both_ends_read_them() {
        let check = Request::Check(CheckRequest {
            action: Action::OnePasswordUnlock,
            pid: 812,
            says: None,
        });
        for (request, written) in [
            (
                check,
                json!({"check": {"action": "com.1password.1Password.unlock", "pid": 812}}),
            ),
            (Request::Offered, json!("offered")),
        ] {
            assert_eq!(serde_json::to_value(&request).unwrap(), written);
            assert_eq!(serde_json::from_value::<Request>(written).unwrap(), request);
        }
        let offered = Offered {
            actions: vec![Action::OnePasswordSshAgent],
        };
        let written = json!({"actions": ["com.1password.1Password.authorizeSshAgent"]});
        assert_eq!(serde_json::to_value(&offered).unwrap(), written);
        assert_eq!(serde_json::from_value::<Offered>(written).unwrap(), offered);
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
            assert!(serde_json::from_value::<Request>(json!({ "check": wrong })).is_err());
        }
        assert!(serde_json::from_value::<CheckReply>(json!({"actions": []})).is_err());
        assert!(serde_json::from_value::<Offered>(json!({"answer": "passed"})).is_err());
    }
}
