// SPDX-License-Identifier: MIT

use super::{
    Reply as Received,
    lever::{ErrorCode, StartDefaults},
    project::Opened,
    side::error,
    wire,
};
use std::collections::BTreeMap;
use wire::Reply;

pub(super) fn known_switch(id: &str) -> bool {
    !id.is_empty() && id.len() <= wire::MAX_SWITCH_ID_BYTES
}

/// Turn on what was asked for and nothing else. Lever adds the person's defaults to a new
/// thread's switches, so each of those that was not named is turned off.
pub(super) fn only_asked(
    mut asked: wire::Switches,
    defaults: StartDefaults<'_>,
    instance: &str,
    model: &str,
) -> wire::Switches {
    for id in defaults.switches(instance, Some(model)).into_keys() {
        asked.entry(id.to_owned()).or_insert(false);
    }
    asked
}

/// Lever puts a retry on a resumed thread's turn and leaves it out of an older page.
pub(super) fn keep_retry(page: &mut [wire::Turn], shown: &[wire::Turn]) {
    for turn in page {
        let known = shown
            .iter()
            .find(|known| known.thread == turn.thread && known.turn == turn.turn);
        if let Some(retry) = known.and_then(|known| known.details.as_ref()?.retry.clone())
            && let Some(details) = &mut turn.details
        {
            details.retry = Some(retry);
        }
    }
}

/// What Lever has told this connection of the threads it has read.
#[derive(Default)]
pub(super) struct Reads(BTreeMap<String, Opened>);

impl Reads {
    pub(super) fn of(&self, thread: &str) -> Option<&Opened> {
        self.0.get(thread)
    }

    /// Whether the change made a difference.
    pub(super) fn change(&mut self, thread: &str, change: impl FnOnce(&mut Opened)) -> bool {
        let opened = self.0.entry(thread.to_owned()).or_default();
        let before = opened.clone();
        change(opened);
        *opened != before
    }

    pub(super) fn forget(&mut self, thread: &str) {
        self.0.remove(thread);
    }
}

pub(super) fn switch_refusal(reply: Received) -> Reply {
    match reply {
        Received::Error {
            code: ErrorCode::Working | ErrorCode::InvalidSwitch | ErrorCode::Refused | ErrorCode::NoThread,
            message,
            ..
        } => Reply::Error { message },
        _ => error("Lever could not change this switch."),
    }
}
