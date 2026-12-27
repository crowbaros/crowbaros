// SPDX-License-Identifier: MIT

use super::{Identifier, decimal};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Cursor {
    epoch: Identifier,
    #[serde(with = "decimal")]
    sequence: u64,
}

impl Cursor {
    /// Start a new epoch on restart or sequence exhaustion.
    pub fn start() -> Result<Self, getrandom::Error> {
        Ok(Self {
            epoch: Identifier::generate()?,
            sequence: 0,
        })
    }

    pub fn next(&self) -> Option<Self> {
        Some(Self {
            epoch: self.epoch.clone(),
            sequence: self.sequence.checked_add(1)?,
        })
    }

    /// Compare a read with a stream position. A changed epoch requires resync.
    pub fn is_after(&self, other: &Self) -> Option<bool> {
        (self.epoch == other.epoch).then_some(self.sequence > other.sequence)
    }

    pub fn follows(&self, previous: &Self) -> bool {
        self.epoch == previous.epoch && previous.sequence.checked_add(1) == Some(self.sequence)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Resume {
    #[serde(default, deserialize_with = "super::optional_record")]
    pub after: Option<Cursor>,
}
