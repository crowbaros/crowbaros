// SPDX-License-Identifier: MIT

use super::{SortKey, TurnId};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadHistory {
    /// How many turns the thread has. `finish` names this count.
    pub turns: u32,
    /// Archiving or deleting the thread waits for its windows on the desktop.
    pub closing: bool,
    #[serde(default, deserialize_with = "crate::remote::optional_record")]
    pub fork_of: Option<ForkSource>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkSource {
    pub thread: String,
    pub turn: TurnId,
}

/// Where a search goes on. It belongs to one text and project.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchCursor {
    pub record: SortKey,
    pub part: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum MessagePart {
    Message {},
    Reply {},
    /// Zero-based index among the messages sent while the turn ran.
    Steer {
        index: u32,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SearchMatch {
    pub thread: String,
    pub project: Option<String>,
    pub turn: TurnId,
    #[serde(deserialize_with = "crate::remote::object")]
    pub part: MessagePart,
    /// Where the match begins in the whole text, in UTF-8 bytes.
    pub offset: u32,
    pub excerpt: String,
}
