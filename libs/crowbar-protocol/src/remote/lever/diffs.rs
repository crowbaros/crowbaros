// SPDX-License-Identifier: MIT

use super::TurnId;
use serde::{Deserialize, Serialize};

/// A page of one file's diff in a turn's changes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadDiff {
    pub thread: String,
    pub turn: TurnId,
    /// Zero-based index in the turn's list of changed files.
    pub file: u32,
    /// The path the list gives for that file.
    pub path: String,
    pub offset: u32,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum FileDiff {
    Text {
        text: String,
        next_offset: Option<u32>,
        /// Lever kept only the start of this diff.
        truncated: bool,
    },
    Binary {},
    Unavailable {},
}
