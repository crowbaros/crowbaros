// SPDX-License-Identifier: MIT

use super::{
    Call, ClientRequest as Local, Reply as Received, io, lever, project,
    side::{Pool, Side, ask, refusal},
    wire,
};
use crowbar_protocol::remote::Cursor;
use std::collections::BTreeMap;
use wire::{Event as Update, Reply, Request};

pub(super) const NO_THREAD: &str = "There is no such thread.";
pub(super) const WAIT_ENDED: &str = "This wait has ended.";

/// The last word sent of each active task.
#[derive(Default)]
pub(super) struct Delegation {
    tasks: BTreeMap<String, (String, wire::Task)>,
}

impl Delegation {
    /// The thread is gone, or a client was told of its tasks another way: the next word of each is news.
    pub(super) fn forget(&mut self, thread: &str) {
        self.tasks.retain(|_, (parent, _)| parent != thread);
    }

    /// What to tell of a task, unless it was told last time.
    pub(super) fn task(&mut self, thread: String, task: &lever::TaskSummary) -> Option<Update> {
        let active = task.state.is_active();
        let task = project::task(task);
        if self.tasks.get(&task.id).is_some_and(|(_, last)| *last == task) {
            return None;
        }
        if active {
            self.tasks.insert(task.id.clone(), (thread.clone(), task.clone()));
        } else {
            self.tasks.remove(&task.id);
        }
        Some(Update::Task {
            thread,
            task: Box::new(task),
        })
    }
}

/// What changed between the waits that are shown and all that Lever has.
pub(super) fn waits_listed(shown: Option<&[wire::Wait]>, listed: &[lever::WaitWire]) -> Option<Update> {
    let known = shown.unwrap_or_default();
    let removed: Vec<_> = known
        .iter()
        .filter(|old| !listed.iter().any(|wait| wait.wait == old.id))
        .map(|old| old.id.clone())
        .collect();
    let waits: Vec<_> = listed
        .iter()
        .map(project::wait)
        .filter(|wait| !known.contains(wait))
        .collect();
    (shown.is_none() || !waits.is_empty() || !removed.is_empty()).then_some(Update::Waits { waits, removed })
}

pub(super) fn wait_changed(shown: Option<&[wire::Wait]>, state: &str, wait: &lever::WaitWire) -> Option<Update> {
    let old = shown.into_iter().flatten().find(|old| old.id == wait.wait);
    let wait = project::wait(wait);
    if state == "ended" {
        return old.map(|old| Update::Waits {
            waits: Vec::new(),
            removed: vec![old.id.clone()],
        });
    }
    (old != Some(&wait)).then(|| Update::Waits {
        waits: vec![wait],
        removed: Vec::new(),
    })
}

/// Look up delegate targets or evidence beside the main connection.
pub(super) fn look_up(call: Call, cursor: Cursor, pool: &Pool) {
    let evidence = matches!(call.request, Request::TaskEvidence { .. });
    let (Request::DelegateTargets { thread } | Request::TaskEvidence { thread }) = &call.request else {
        return;
    };
    let thread = thread.clone();
    pool.start(call, move |side| {
        if evidence {
            task_evidence(&side, thread, cursor)
        } else {
            delegate_targets(&side, thread, cursor)
        }
    });
}

fn delegate_targets(side: &Side, thread: String, cursor: Cursor) -> io::Result<Reply> {
    let request = Local::DelegateTargets {
        thread: Some(thread.clone()),
        project: None,
        cwd: None,
        parent_instance: None,
        parent_mode: None,
        instance: None,
    };
    Ok(match ask(&mut side.connect(side.deadline)?, request, side.deadline)? {
        Received::DelegateTargets {
            thread: id,
            capacity,
            targets,
            ..
        } if id == thread => Reply::DelegateTargets {
            cursor,
            thread,
            places: capacity.as_ref().map(project::places),
            targets: targets.iter().map(project::target).collect(),
        },
        other => refusal(other),
    })
}

fn task_evidence(side: &Side, thread: String, cursor: Cursor) -> io::Result<Reply> {
    let request = Local::TaskEvidence { thread: thread.clone() };
    Ok(match ask(&mut side.connect(side.deadline)?, request, side.deadline)? {
        Received::TaskEvidence { thread: id, evidence } if id == thread => Reply::TaskEvidence {
            cursor,
            thread,
            evidence: evidence.as_deref().map(project::evidence),
        },
        other => refusal(other),
    })
}

#[cfg(test)]
mod tests;
