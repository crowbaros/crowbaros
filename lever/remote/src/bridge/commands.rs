// SPDX-License-Identifier: MIT

use super::{ClientRequest as Local, Reply as Received, lever, project, side::error, wire};
use crowbar_protocol::remote::Cursor;
use lever::{CommandInfo, ErrorCode};
use std::{
    collections::BTreeMap,
    hash::{DefaultHasher, Hash, Hasher},
};
use wire::{CommandKind, Reply};

pub(super) fn ask(thread: Option<String>, instance: Option<String>) -> Option<Local> {
    (thread.is_none() || instance.is_none()).then_some(Local::Commands { thread, instance })
}

/// Nothing for a refusal that can reach the client as it is.
pub(super) fn reply(received: &Received, cursor: Cursor) -> Option<Reply> {
    match received {
        Received::Commands {
            commands,
            known,
            fallback,
            ..
        } => {
            let filled_in = *fallback
                && !commands.is_empty()
                && commands
                    .iter()
                    .all(|command| command.kind == lever::CommandKind::Compact);
            let (commands, more) = project::commands(commands);
            Some(Reply::Commands {
                cursor,
                commands,
                known: *known && !filled_in,
                more,
            })
        }
        Received::Error {
            code: ErrorCode::NotInstalled | ErrorCode::UnsupportedVersion,
            ..
        } => Some(error("This harness is unavailable.")),
        _ => None,
    }
}

/// A fingerprint of the commands each thread last offered.
#[derive(Default)]
pub(super) struct Offered(BTreeMap<String, u64>);

impl Offered {
    pub(super) fn changed(&mut self, thread: &str, commands: &[CommandInfo]) -> bool {
        let latest = fingerprint(commands);
        self.0.insert(thread.to_owned(), latest) != Some(latest)
    }

    /// A list that a client was given, and not in an event, makes the next event count.
    pub(super) fn told(&mut self, received: &Received) {
        if let Received::Commands {
            thread: Some(thread),
            commands,
            ..
        } = received
            && self.0.get(thread) != Some(&fingerprint(commands))
        {
            self.0.remove(thread);
        }
    }

    pub(super) fn forget(&mut self, thread: &str) {
        self.0.remove(thread);
    }
}

/// Descriptions count only where they hold a switch's state. Others can change with each token used.
fn fingerprint(commands: &[CommandInfo]) -> u64 {
    let mut hasher = DefaultHasher::new();
    let (commands, more) = project::commands(commands);
    more.hash(&mut hasher);
    for command in commands {
        let state = matches!(command.kind, CommandKind::Planning | CommandKind::Speed).then_some(command.description);
        (command.kind, command.name, command.hint, state).hash(&mut hasher);
    }
    hasher.finish()
}

#[cfg(test)]
mod tests;
