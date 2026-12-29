// SPDX-License-Identifier: MIT

use super::{attachments::attachments, changes, details, images, local, wire};
use wire::{Row, State, SubagentItem, TextSource};

pub(crate) fn queued_state(state: &local::QueuedState) -> wire::QueuedState {
    use local::QueuedState as From;
    use wire::QueuedState as To;
    match state {
        From::Queued => To::Queued,
        From::Steering => To::Steering,
        From::Confirming => To::Confirming,
        From::Uncertain | From::Other(_) => To::Uncertain,
        From::Going => To::Going,
        From::Dropped => To::Dropped,
        From::Sent => To::Sent,
        From::Removed => To::Removed,
    }
}

pub(crate) fn turn(id: &str, record: &local::TurnWire, thread: Option<&local::ThreadSummary>) -> wire::Turn {
    use local::TurnState;
    wire::Turn {
        thread: id.to_owned(),
        turn: wire::TurnId(record.turn),
        state: match record.state {
            TurnState::Working => State::Running,
            TurnState::Done => State::Done,
            TurnState::Stopped => State::Stopped,
            TurnState::Failed => State::Failed,
            TurnState::Interrupted | TurnState::Other(_) => State::Interrupted,
        },
        message: record.message.clone(),
        answer: record.answer.clone(),
        error: record.error.clone(),
        rows: rows(record),
        queued: record
            .queued
            .iter()
            .map(|q| wire::Queued {
                id: q.id.clone(),
                text: q.text.clone(),
                state: queued_state(&q.state),
                attachments: attachments(record.turn, &q.images, &q.documents),
            })
            .collect(),
        cut: record.cut.iter().filter_map(source).collect(),
        images: images::ids(record),
        changes: record.changes.map(changes),
        attachments: attachments(record.turn, &record.images, &record.documents),
        details: Some(details::turn(record, thread)),
    }
}

fn source(cut: &local::CutText) -> Option<TextSource> {
    use local::TurnText;
    Some(match cut.text {
        TurnText::Message => TextSource::Message {},
        TurnText::Answer => TextSource::Answer {},
        TurnText::Act => TextSource::Work { id: cut.act.clone()? },
        TurnText::Thought => TextSource::Thought {
            id: cut.thought.clone()?,
        },
        TurnText::SubagentMessage => TextSource::SubagentMessage {
            subagent: cut.subagent.clone()?,
            index: cut.index?.try_into().ok()?,
        },
        TurnText::SubagentAct => TextSource::SubagentWork {
            subagent: cut.subagent.clone()?,
            id: cut.act.clone()?,
        },
        TurnText::Other => return None,
    })
}

fn rows(turn: &local::TurnWire) -> Vec<Row> {
    let mut rows = Vec::new();
    let mut add = |at: Option<u64>, seq: Option<u64>, row: &dyn Fn(u32) -> Row| {
        let at = u32::try_from(at.unwrap_or_default()).unwrap_or(u32::MAX);
        rows.push(((at, seq.unwrap_or(u64::MAX)), row(at)));
    };
    for steer in &turn.steered {
        add(steer.at, steer.seq, &|at| Row::Steer {
            at,
            text: steer.text.clone(),
            attachments: attachments(turn.turn, &steer.images, &steer.documents),
        });
    }
    for thought in &turn.thoughts {
        add(thought.at, thought.seq, &|at| Row::Thought {
            at,
            id: thought.id.clone(),
            preview: thought.text.clone(),
        });
    }
    for act in &turn.acts {
        add(act.at, act.seq, &|at| Row::Work {
            at,
            work: work(turn, act, None),
        });
    }
    for child in &turn.subagents {
        add(child.at, child.seq, &|at| child_row(turn, at, child));
    }
    for compaction in &turn.compactions {
        add(compaction.at, compaction.seq, &|at| details::compaction(at, compaction));
    }
    rows.sort_by_key(|(key, _)| *key);
    rows.into_iter().map(|(_, row)| row).collect()
}

fn work(turn: &local::TurnWire, act: &local::ActWire, subagent: Option<&str>) -> wire::Work {
    use local::ActState;
    wire::Work {
        id: act.id.clone(),
        title: act.title.clone(),
        state: match act.state {
            ActState::Pending | ActState::Working | ActState::Background => State::Running,
            ActState::Stopped => State::Stopped,
            ActState::Failed => State::Failed,
            ActState::Done => State::Done,
            ActState::Other(_) => State::Interrupted,
        },
        preview: act.detail.clone().unwrap_or_default(),
        background: act.state == ActState::Background,
        outcome: details::outcome(turn, &act.id, subagent),
    }
}

fn child_row(turn: &local::TurnWire, at: u32, child: &local::SubagentWire) -> Row {
    use local::SubagentState;
    let mut items = Vec::new();
    for message in &child.messages {
        items.push((
            message.seq,
            SubagentItem::Message {
                role: message.role.clone(),
                text: message.text.clone(),
            },
        ));
    }
    for act in &child.acts {
        let work = work(turn, act, Some(&child.id));
        items.push((act.seq, SubagentItem::Work { work }));
    }
    items.sort_by_key(|(seq, _)| seq.unwrap_or(u64::MAX));
    Row::Subagent {
        at,
        id: child.id.clone(),
        title: child.title.clone(),
        state: match child.state {
            SubagentState::Working => State::Running,
            SubagentState::Done => State::Done,
            SubagentState::Stopped => State::Stopped,
            SubagentState::Failed => State::Failed,
            SubagentState::Interrupted | SubagentState::Other(_) => State::Interrupted,
        },
        items: items.into_iter().map(|(_, item)| item).collect(),
    }
}
