// SPDX-License-Identifier: MIT

use super::{local, wire};
use wire::{SortKey, TurnId};

fn small(count: impl TryInto<u32>) -> u32 {
    count.try_into().unwrap_or(u32::MAX)
}

pub(super) fn parent(parent: &local::TaskParent) -> wire::ThreadParent {
    wire::ThreadParent {
        thread: parent.thread.clone(),
        turn: TurnId(parent.turn),
        task: parent.task.clone(),
        independent: parent.independent,
    }
}

pub(crate) fn wait(wait: &local::WaitWire) -> wire::Wait {
    wire::Wait {
        id: wait.wait.clone(),
        thread: wait.thread.clone(),
        on: wait.on.clone(),
        what: wait.what.clone(),
        note: wait.note.clone(),
        repeat: wait.repeat,
        held: wait.held.clone(),
        next: wait.next.map(SortKey),
        ends_session_jobs: wait.on == "session",
    }
}

fn state(state: &local::TaskState) -> wire::TaskState {
    use local::TaskState as From;
    use wire::TaskState as To;
    match state {
        From::Starting => To::Starting,
        From::Working => To::Working,
        From::Done => To::Done,
        From::Failed => To::Failed,
        From::Stopped => To::Stopped,
        From::Interrupted | From::Other(_) => To::Interrupted,
        From::Refused => To::Refused,
    }
}

fn starting_again(task: &local::TaskSummary) -> Option<String> {
    let reason = task.retry_reason()?;
    Some(format!("{}. {reason}", task.retry_status()?))
}

pub(crate) fn task(task: &local::TaskSummary) -> wire::Task {
    let elsewhere = matches!(task.fleet.as_deref(), Some(local::FleetTaskView::Outgoing { .. }));
    wire::Task {
        id: task.id.clone(),
        group: task.group.clone(),
        turn: TurnId(task.turn),
        position: small(task.position),
        purpose: task.purpose.clone(),
        state: state(&task.state),
        start_status: task.wait_status().or_else(|| starting_again(task)),
        instance: task.instance.clone(),
        model: task.model.clone(),
        effort: task.effort.clone(),
        child: task.child.as_ref().filter(|_| !elsewhere).map(|child| wire::TaskChild {
            thread: child.thread.clone(),
            turn: TurnId(child.turn),
        }),
        paired: task.fleet.as_deref().map(|view| wire::Paired {
            machine: view.machine().name.clone(),
            state: view.status().map(|state| state.label().to_owned()),
        }),
        waiting: task.waiting,
        independent: task.independent,
        activity: task.activity.clone(),
        excerpt: task.excerpt.clone(),
        error: task.error.clone(),
        started: SortKey(task.started),
        ended: task.ended.map(SortKey),
    }
}

pub(crate) fn places(capacity: &local::DelegateCapacity) -> wire::Places {
    wire::Places {
        limit: small(capacity.limit),
        active: small(capacity.active),
        available: small(capacity.available),
    }
}

pub(crate) fn target(target: &local::DelegateTarget) -> wire::DelegateTarget {
    wire::DelegateTarget {
        instance: target.instance.clone(),
        name: target.name.clone(),
        available: target.status == local::DelegateStatus::Available,
        reason: target.reason().to_owned(),
        allows: target.allows.clone(),
        models: target
            .models
            .iter()
            .map(|model| wire::TargetModel {
                id: model.id.clone(),
                efforts: model.efforts.clone().unwrap_or_default(),
            })
            .collect(),
    }
}

pub(crate) fn evidence(evidence: &local::DelegateEvidence) -> wire::Evidence {
    let turn = |turn: &local::EvidenceTurn| wire::EvidenceTurn {
        turn: TurnId(turn.turn),
        folder_changed: turn.source.as_ref().and_then(|source| source.folder_changed),
        settings_changed: turn.source.as_ref().and_then(|source| source.settings_changed),
    };
    wire::Evidence {
        task: evidence.task.clone(),
        checked: evidence.checked.map(SortKey),
        assigned: turn(&evidence.assigned),
        latest: evidence.latest.as_ref().map(turn),
    }
}

#[cfg(test)]
mod tests;
