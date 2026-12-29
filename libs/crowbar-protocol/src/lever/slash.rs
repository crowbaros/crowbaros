// SPDX-License-Identifier: MIT
use super::{CommandInfo, CommandKind};

/// A command of the drawer's own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DrawerCommand {
    Model,
    Effort,
    Mode,
    DefaultMode,
    FreeModels,
    SignIn,
    Settings,
    New,
    Launch,
    Threads,
    Project,
    Stop,
    Archive,
    Delete,
    Side,
    Btw,
}

impl DrawerCommand {
    /// Every command of the drawer's, in the order the list has them.
    pub const ALL: [Self; 16] = [
        Self::Model,
        Self::Effort,
        Self::Mode,
        Self::DefaultMode,
        Self::FreeModels,
        Self::SignIn,
        Self::Settings,
        Self::New,
        Self::Launch,
        Self::Threads,
        Self::Project,
        Self::Stop,
        Self::Archive,
        Self::Delete,
        Self::Side,
        Self::Btw,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Effort => "effort",
            Self::Mode => "mode",
            Self::DefaultMode => "default-mode",
            Self::FreeModels => "free-models",
            Self::SignIn => "sign-in",
            Self::Settings => "settings",
            Self::New => "new",
            Self::Launch => "launch",
            Self::Threads => "threads",
            Self::Project => "project",
            Self::Stop => "stop",
            Self::Archive => "archive",
            Self::Delete => "delete",
            Self::Side => "side",
            Self::Btw => "btw",
        }
    }

    pub fn named(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|own| own.name().eq_ignore_ascii_case(name))
    }
}

/// A command name without its leading slash.
pub fn valid_slash_name(name: &str) -> bool {
    name.as_bytes().first().is_some_and(u8::is_ascii_alphanumeric)
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':' | b'.'))
}

/// A leading command can be sent before a harness lists it. Inside prose only
/// whole, whitespace-delimited names offered by the harness count. When the
/// catalog is unknown, defer history for a possible command until the next turn.
pub fn has_harness_command(text: &str, commands: Option<&[CommandInfo]>) -> bool {
    text.split_whitespace().enumerate().any(|(position, word)| {
        let Some(name) = word.strip_prefix('/').filter(|name| valid_slash_name(name)) else {
            return false;
        };
        position == 0
            || DrawerCommand::named(name).is_none()
                && commands.is_none_or(|known| {
                    known
                        .iter()
                        .any(|command| command.kind != CommandKind::Skill && command.name == name)
                })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn only_whole_advertised_names_in_prose_are_commands(
            name in "[a-zA-Z0-9][a-zA-Z0-9_.:-]{0,30}",
            left in "[ \\n\\r\\t\\p{Zs}]{1,3}",
            right in "[ \\n\\r\\t\\p{Zs}]{1,3}",
        ) {
            let commands = [CommandInfo { name: name.clone(), ..Default::default() }];
            let matches = |text: &str| has_harness_command(text, Some(&commands));
            prop_assert!(valid_slash_name(&name));
            let leading = format!("/{name}{right}a/b");
            prop_assert!(matches(&leading));
            let prompt = format!("First /tmp/foo{left}/{name}{right}last");
            prop_assert_eq!(matches(&prompt), DrawerCommand::named(&name).is_none());
            prop_assert!(!has_harness_command(&prompt, Some(&[])));
            for word in [format!("a/{name}"), format!("//{name}"), format!("/{name}/file"), format!("/{name}+")] {
                let text = format!("First{left}{word}{right}last");
                prop_assert!(!has_harness_command(&text, None));
            }
        }
    }

    #[test]
    fn skills_and_drawer_names_are_not_inline_harness_commands() {
        let skill = CommandInfo {
            kind: CommandKind::Skill,
            name: "read".into(),
            ..Default::default()
        };
        assert!(!has_harness_command("Please /read", Some(&[skill])));
        for own in DrawerCommand::ALL {
            let command = CommandInfo {
                name: own.name().into(),
                ..Default::default()
            };
            let text = format!("Mention /{}", own.name());
            assert!(!has_harness_command(&text, Some(&[command])));
            assert!(!has_harness_command(&text, None));
        }
    }

    #[test]
    fn unreported_and_empty_catalogs_do_not_claim_directories() {
        for commands in [None, Some(&[][..])] {
            for text in [
                "Check /tmp",
                "Read /etc",
                "/tmp is full\nsee the screenshot",
                " /stop",
                "/delete\nexplain",
            ] {
                assert!(!has_harness_command(text, commands), "{text:?}");
            }
        }
    }

    #[test]
    fn native_controls_are_standalone_and_compact_can_be_forwarded() {
        for (kind, name) in [
            (CommandKind::Planning, "plan"),
            (CommandKind::Speed, "fast"),
            (CommandKind::Context, "context"),
            (CommandKind::Limits, "limits"),
            (CommandKind::Compact, "compact"),
            (CommandKind::Slash, "review"),
        ] {
            let offer = [CommandInfo {
                name: name.into(),
                kind,
                ..Default::default()
            }];
            assert!(has_harness_command(&format!("/{name}"), Some(&offer)));
            assert_eq!(
                has_harness_command(&format!("Please /{name} here"), Some(&offer)),
                matches!(kind, CommandKind::Compact | CommandKind::Slash),
                "{name}"
            );
        }
    }
}
