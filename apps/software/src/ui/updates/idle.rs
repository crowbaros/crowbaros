// SPDX-License-Identifier: MIT

use super::{Calls, Updates};
use crowbar_actions::error::ActionError;
use crowbar_actions::snapshots::SnapshotInventory;
use crowbar_ui::UiPalette;

fn nothing() -> ActionError {
    ActionError::unavailable("There is no real machine here.")
}

impl Calls {
    pub(crate) const IDLE: Self = Self {
        check: |_| Err(nothing()),
        start: |_, _| Err(nothing()),
        cancel: |_, _| Err(nothing()),
        snapshots: || {
            Ok(SnapshotInventory {
                snapshots: Vec::new(),
                pending: None,
            })
        },
        go_back: |_| Err(nothing()),
        restart: || Err(nothing()),
    };
}

impl Updates {
    pub(crate) fn wear(&mut self, palette: UiPalette) {
        self.palette = palette;
    }
}
