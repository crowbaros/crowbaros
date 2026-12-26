// SPDX-License-Identifier: MIT

use super::{JobKind, keep, kept, lock_in};
use crate::error::ActionError;
use serde::{Deserialize, Serialize};
use std::path::Path;

pub(super) const FILE: &str = "seen.json";
const LOCK: &str = "seen.lock";

#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Seen {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    update: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    app: Option<String>,
}

impl Seen {
    pub(super) fn read(folder: &Path) -> Self {
        kept(&folder.join(FILE)).ok().flatten().unwrap_or_default()
    }

    pub(super) fn change(
        folder: &Path,
        change: impl FnOnce(&mut Self) -> Result<(), ActionError>,
    ) -> Result<(), ActionError> {
        let lock = lock_in(folder, LOCK)?;
        lock.lock()
            .map_err(|e| ActionError::io(format!("Cannot note that this was seen: {e}")))?;
        let was = Self::read(folder);
        let mut seen = was.clone();
        change(&mut seen)?;
        if seen == was {
            Ok(())
        } else {
            keep(&folder.join(FILE), &seen)
        }
    }

    pub(super) const fn last(&mut self, kind: JobKind) -> &mut Option<String> {
        match kind {
            JobKind::Update => &mut self.update,
            JobKind::App => &mut self.app,
        }
    }
}
