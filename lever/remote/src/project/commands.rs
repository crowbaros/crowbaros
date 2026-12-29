// SPDX-License-Identifier: MIT

use super::{local, wire};
use local::{CommandInfo, CommandKind as Kind, DrawerCommand, valid_slash_name};
use wire::{Command, CommandKind};

const COMMANDS: usize = 1024;
const NAME_BYTES: usize = 128;
const TEXT_CHARS: usize = 240;

/// The commands a client can send, and whether there are more than fit in a reply.
pub(crate) fn commands(list: &[CommandInfo]) -> (Vec<Command>, bool) {
    let mut offered = list.iter().filter(|command| sendable(command)).map(command);
    let commands = offered.by_ref().take(COMMANDS).collect();
    (commands, offered.next().is_some())
}

fn sendable(command: &CommandInfo) -> bool {
    let name = &command.name;
    (1..=NAME_BYTES).contains(&name.len())
        && (command.kind == Kind::Skill || valid_slash_name(name) && DrawerCommand::named(name).is_none())
}

fn command(command: &CommandInfo) -> Command {
    Command {
        kind: match command.kind {
            Kind::Slash => CommandKind::Slash,
            Kind::Skill => CommandKind::Skill,
            Kind::Compact => CommandKind::Compact,
            Kind::Planning => CommandKind::Planning,
            Kind::Speed => CommandKind::Speed,
            Kind::Context => CommandKind::Context,
            Kind::Limits => CommandKind::Limits,
        },
        name: command.name.clone(),
        description: line(&command.description),
        hint: command.hint.as_deref().map(line).filter(|hint| !hint.is_empty()),
    }
}

fn line(text: &str) -> String {
    let words: Vec<_> = text.split_whitespace().collect();
    words.join(" ").chars().take(TEXT_CHARS).collect()
}

#[cfg(test)]
mod tests;
