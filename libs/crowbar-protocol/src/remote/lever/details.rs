// SPDX-License-Identifier: MIT

use super::{Event, Instance, Reply, Row, Snapshot, State, SubagentItem, Thread, Turn, TurnId};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// The most bytes the ID of a switch may have in a request.
pub const MAX_SWITCH_ID_BYTES: usize = 64;

/// Switches by ID, each on or off. One that is absent has not been chosen.
pub type Switches = BTreeMap<String, bool>;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ThreadDetails {
    pub finished: bool,
    /// A Model is writing the title.
    pub titling: bool,
    /// How the newest turn stands, or running while a subagent still works.
    /// Absent before the first turn.
    pub last_turn: Option<State>,
    /// The harness's name.
    pub harness: Option<String>,
    /// Absent when the harness instance is off or removed.
    #[serde(default, deserialize_with = "super::super::optional_record")]
    pub mark: Option<HarnessMark>,
    /// Absent until the bridge reads the thread's turns.
    pub switches: Option<Switches>,
    #[serde(default, deserialize_with = "super::super::optional_record")]
    pub suggestion: Option<Suggestion>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HarnessMark {
    /// The program, such as `codex`. A newer host can name one a client does not know.
    pub kind: String,
    /// A colour as `#RRGGBB`.
    pub accent: String,
}

/// A message the harness suggests after the named turn.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suggestion {
    pub turn: TurnId,
    pub text: String,
}

/// Times are Unix seconds.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct TurnDetails {
    pub started: Option<i64>,
    pub ended: Option<i64>,
    #[serde(default, deserialize_with = "super::super::optional_record")]
    pub failure: Option<Failure>,
    /// At most one turn of a thread has it.
    #[serde(default, deserialize_with = "super::super::optional_record")]
    pub retry: Option<Retry>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Failure {
    pub cause: Cause,
    /// One sentence for the person. Absent for [`Cause::Other`].
    pub reason: Option<String>,
    pub harness: String,
    pub resets_at: Option<i64>,
    /// The turn waits for the person to sign in on the desktop.
    pub sign_in: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Cause {
    Unreachable,
    NotSignedIn,
    UsageLimit,
    RateLimited,
    ModelUnavailable,
    HarnessMissing,
    HarnessStopped,
    Other,
}

/// The person may send the turn's message again.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Retry {
    /// What to ask first, because work may happen twice.
    pub warning: Option<String>,
    /// What the message sent again will lack.
    pub leaves_out: Option<String>,
    /// The message can go to another harness or Model instead.
    pub choose_model: bool,
}

/// What became of the permission an act asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Allowed,
    AlwaysAllowed,
    Declined,
    Withdrawn,
    Answered,
}

/// A setting of a Model that is on or off, apart from its effort.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Switch {
    pub id: String,
    pub label: String,
    pub description: String,
}

fn threads(threads: &mut [Thread]) {
    for thread in threads {
        thread.details = None;
    }
}

fn turn(turn: &mut Turn) {
    turn.details = None;
    turn.rows.retain_mut(|row| {
        match row {
            Row::Compaction { .. } => return false,
            Row::Work { work, .. } => work.outcome = None,
            Row::Subagent { items, .. } => {
                for item in items {
                    if let SubagentItem::Work { work } = item {
                        work.outcome = None;
                    }
                }
            }
            Row::Steer { .. } | Row::Thought { .. } => {}
        }
        true
    });
}

fn instances(instances: &mut [Instance]) {
    for instance in instances {
        instance.mark = None;
        for model in &mut instance.models {
            model.switches = None;
        }
    }
}

pub(super) fn drop_from_reply(reply: &mut Reply) {
    match reply {
        Reply::Threads { threads: list, .. } => threads(list),
        Reply::Turns { turns, .. } => turns.iter_mut().for_each(turn),
        Reply::Choices { instances: list, .. } => instances(list),
        _ => {}
    }
}

pub(super) fn drop_from_event(event: &mut Event) {
    match event {
        Event::Threads { threads: list, .. } => threads(list),
        Event::Turn { turn: item } => turn(item),
        _ => {}
    }
}

pub(super) fn drop_from_snapshot(snapshot: &mut Snapshot) {
    threads(&mut snapshot.threads);
    snapshot.turns.iter_mut().for_each(turn);
}
