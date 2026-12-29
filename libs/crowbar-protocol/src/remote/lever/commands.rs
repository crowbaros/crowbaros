// SPDX-License-Identifier: MIT

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CommandKind {
    Slash,
    /// Typed as `$name`. Every other kind is typed as `/name`.
    Skill,
    Compact,
    Planning,
    Speed,
    Context,
    Limits,
}

/// A command the harness offers in the composer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub kind: CommandKind,
    pub name: String,
    pub description: String,
    pub hint: Option<String>,
}
