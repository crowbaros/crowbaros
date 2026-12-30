// SPDX-License-Identifier: MIT
use super::{AgentEffect, AgentState, FocusTarget};
use crate::agent::Turn;
use crate::agent::types::{Act, ActState, AgentCommand, AgentEvent, ResumedThread};
use crowbar_protocol::lever::{
    DelegateEvidence, EvidenceSource, EvidenceTurn, OverlapEvidence, RecoverTasks, RecoveryAction, TaskSummary,
    ThreadCopy,
};
use std::ops::Range;
use std::path::Path;
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum RecheckState {
    Ready,
    Busy,
    Unavailable,
}

impl RecheckState {
    pub(crate) fn blocker(self) -> Option<&'static str> {
        match self {
            Self::Ready => None,
            Self::Busy => Some("Wait for this thread to finish, then send the recheck again."),
            Self::Unavailable => Some("This assignment is no longer available."),
        }
    }
}

pub(crate) fn changed(source: &EvidenceSource, evidence: &DelegateEvidence) -> Option<&'static str> {
    if revision_changed(source, evidence) {
        Some("Revision changed")
    } else {
        metadata_change(source)
    }
}

pub(crate) fn revision_changed(source: &EvidenceSource, evidence: &DelegateEvidence) -> bool {
    source.revision.is_some() && evidence.revision.is_some() && source.revision != evidence.revision
}

pub(crate) fn metadata_change(source: &EvidenceSource) -> Option<&'static str> {
    if source.folder_changed == Some(true) && source.settings_changed == Some(true) {
        Some("Files and settings changed")
    } else if source.folder_changed == Some(true) {
        Some("Files changed")
    } else if source.settings_changed == Some(true) {
        Some("Lever settings changed")
    } else {
        None
    }
}

pub(crate) fn recheck_target(record: &DelegateEvidence) -> &EvidenceTurn {
    let assigned = &record.assigned;
    let Some(latest) = record.latest.as_ref().filter(|turn| turn.answer_bytes > 0) else {
        return assigned;
    };
    let differs = |turn: &EvidenceTurn| {
        turn.source
            .as_ref()
            .is_some_and(|source| changed(source, record).is_some())
    };
    if assigned.answer_bytes == 0 || (!differs(assigned) && differs(latest)) {
        latest
    } else {
        assigned
    }
}

pub(crate) fn own_copy(state: &AgentState) -> Option<&ThreadCopy> {
    state.task_parent()?;
    state.open_thread_summary()?.copy.as_deref()
}

fn copied_folder<'a>(parent: Option<&'a AgentState>, state: &'a AgentState) -> Option<&'a str> {
    let copy = own_copy(state)?;
    let link = state.task_parent()?;
    let given_in = parent.filter(|parent| parent.thread() == Some(&link.thread));
    given_in.and_then(AgentState::cwd).or(Some(copy.copy_source.as_str()))
}

pub(super) fn recheck_message(state: &AgentState, record: &DelegateEvidence) -> String {
    let target = recheck_target(record);
    let turn = target.turn;
    let (current, only_read) = record.folder.as_ref().map_or_else(
        || ("the current files".to_owned(), ""),
        |folder| {
            (
                format!("the project as it is now in {folder}"),
                " Read there and change nothing in it.",
            )
        },
    );
    if target.answer_bytes == 0 {
        return format!("Check the assignment from turn {turn} against {current}.{only_read} What did you find?");
    }
    let finding = state
        .turns()
        .iter()
        .find(|t| t.turn == turn)
        .and_then(crate::agent::Turn::finding_excerpt);
    let focus = finding.map_or_else(
        || format!("Recheck turn {turn} against {current}."),
        |quote| format!("In turn {turn} you wrote “{quote}” Recheck this against {current}."),
    );
    format!("{focus}{only_read} What changed and what still holds?")
}

#[derive(Debug)]
enum ParentRequest {
    Side(String),
    Task { child: String, parent: String },
}

#[derive(Debug, Default)]
pub(super) struct OpenChild {
    pub(super) promotion: Option<String>,
    pub(super) repeat: Option<RecoverTasks>,
    pub(super) recovering: Option<RecoverTasks>,
    waiting: Option<ParentRequest>,
    parent: Option<Arc<AgentState>>,
    pub(super) evidence: Option<Arc<DelegateEvidence>>,
    pub(super) details: bool,
    pub(super) checking: bool,
    in_flight: Option<String>,
    again: bool,
}

impl OpenChild {
    pub(super) fn recheck(&self, state: &AgentState, task: &str) -> RecheckState {
        let open = self
            .evidence
            .as_ref()
            .is_some_and(|evidence| evidence.task == task && evidence.outcome.is_active());
        if state.task_parent().is_none_or(|link| link.task != task) {
            RecheckState::Unavailable
        } else if open || state.working() || state.can_stop() {
            RecheckState::Busy
        } else {
            RecheckState::Ready
        }
    }

    pub(super) fn can_recover(&self, state: &AgentState, request: &RecoverTasks) -> bool {
        if !state.connected()
            || state.is_busy()
            || state.list_view()
            || self.recovering.is_some()
            || self.repeat.as_ref().is_some_and(|pending| pending != request)
        {
            return false;
        }
        let beside = self.parent(state);
        let Some(parent) = std::iter::once(state)
            .chain(beside.as_deref())
            .find(|record| record.thread() == Some(request.thread.as_str()))
        else {
            return false;
        };
        if parent.pending_move().is_some() {
            return false;
        }
        std::iter::once(parent.earlier_tasks())
            .chain(parent.turns().iter().map(|turn| turn.tasks.as_slice()))
            .flat_map(|tasks| tasks.chunk_by(|a, b| a.group == b.group))
            .any(|group| {
                group[0].group == request.group
                    && request.action.request(&request.thread, group).as_ref() == Some(request)
            })
    }

    pub(super) fn recover(
        &mut self,
        state: &AgentState,
        request: RecoverTasks,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if !self.can_recover(state, &request)
            || (matches!(request.action, RecoveryAction::SendAgain { .. }) && self.repeat.as_ref() != Some(&request))
        {
            return false;
        }
        self.repeat = None;
        self.recovering = Some(request.clone());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::RecoverTasks(request)));
        true
    }

    pub(super) fn confirming_promotion(&self, state: &AgentState) -> bool {
        state.connected()
            && !state.list_view()
            && state
                .promotion_source()
                .is_some_and(|id| self.promotion.as_deref() == Some(id))
    }

    pub(super) fn parent(&self, state: &AgentState) -> Option<Arc<AgentState>> {
        let thread = state
            .visible_parent()
            .map(|p| p.thread.as_str())
            .or_else(|| state.beside_parent())?;
        self.parent.as_ref().filter(|p| p.thread() == Some(thread)).cloned()
    }

    pub(super) fn begin_launch(
        &mut self,
        state: &AgentState,
        thread: &str,
        id: &str,
        started: std::time::Instant,
    ) -> bool {
        if self.parent(state).is_none_or(|parent| parent.thread() != Some(thread)) {
            return false;
        }
        self.parent
            .as_mut()
            .is_some_and(|parent| Arc::make_mut(parent).begin_launch(id, started))
    }

    pub(super) fn clear(&mut self) {
        *self = Self {
            in_flight: self.in_flight.take(),
            ..Self::default()
        };
    }

    pub(super) fn check(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        if state.connected()
            && state.task_parent().is_some()
            && !state.list_view()
            && let Some(thread) = state.thread()
        {
            self.request(thread, effects);
        }
    }

    fn request(&mut self, thread: &str, effects: &mut Vec<AgentEffect>) {
        self.checking = true;
        if self.in_flight.is_some() {
            self.again = true;
            return;
        }
        self.in_flight = Some(thread.to_owned());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::TaskEvidence {
            thread: thread.to_owned(),
        }));
    }

    pub(super) fn open_side(&mut self, parent: &str, effects: &mut Vec<AgentEffect>) {
        self.clear();
        self.waiting = Some(ParentRequest::Side(parent.to_owned()));
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SideParent {
            thread: parent.to_owned(),
        }));
    }

    fn request_parent(&mut self, child: &str, parent: &str, working: bool, effects: &mut Vec<AgentEffect>) {
        self.waiting = Some(ParentRequest::Task {
            child: child.to_owned(),
            parent: parent.to_owned(),
        });
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::TaskParent {
            thread: child.to_owned(),
        }));
        if !working {
            self.request(child, effects);
        }
    }

    fn open(&mut self, child: &ResumedThread, effects: &mut Vec<AgentEffect>) {
        if let Some(side) = child.side.as_ref().filter(|s| !s.independent) {
            return self.open_side(&side.thread, effects);
        }
        self.clear();
        if let Some(link) = &child.parent {
            self.request_parent(&child.thread, &link.thread, child.working, effects);
        }
    }

    fn receive(&mut self, state: &AgentState, thread: &str, parent: Option<&ResumedThread>) -> bool {
        let expected = match &self.waiting {
            Some(ParentRequest::Side(id)) if thread == id && state.beside_parent() == Some(id) => id,
            Some(ParentRequest::Task { child, parent })
                if thread == child
                    && state.thread() == Some(thread)
                    && state.task_parent().is_some_and(|link| &link.thread == parent) =>
            {
                parent
            }
            _ => return false,
        };
        if parent.is_some_and(|p| &p.thread != expected || p.side.as_ref().is_some_and(|side| !side.independent)) {
            return false;
        }
        self.waiting = None;
        if let Some(parent) = parent {
            let mut record = AgentState::new(false);
            record.apply(AgentEvent::Resumed(parent.clone()), false);
            self.parent = Some(Arc::new(record));
        }
        true
    }

    pub(super) fn update(&mut self, state: &AgentState, event: &AgentEvent, effects: &mut Vec<AgentEffect>) -> bool {
        let settled = match event {
            AgentEvent::Task { thread, task } => {
                let cancelled = self.repeat.take_if(|r| r.invalidated_by(thread, task)).is_some();
                if cancelled {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
                self.recovering.take_if(|r| r.invalidated_by(thread, task)).is_some() || cancelled
            }
            AgentEvent::Error {
                request: Some(group), ..
            } => self.recovering.take_if(|r| &r.group == group).is_some(),
            _ => false,
        };
        let changed = self.apply_event(state, event, effects) || settled;
        if changed
            && let Some(evidence) = self.evidence.as_mut().filter(|e| e.outcome.is_active())
            && let Some(task) = assigned_task(self.parent.as_deref(), state, evidence)
            && !task.state.is_active()
        {
            Arc::make_mut(evidence).outcome = task.state.clone();
        }
        if changed
            && matches!(event, AgentEvent::Message {thread, origin:Some(crowbar_protocol::lever::TurnOrigin::TaskResult), ..} if state.task_parent().is_some_and(|link| &link.thread == thread))
            && self.evidence.as_ref().is_none_or(|e| e.return_turn.is_none())
            && !state.working()
        {
            self.check(state, effects);
        }
        changed
    }

    fn apply_event(&mut self, state: &AgentState, event: &AgentEvent, effects: &mut Vec<AgentEffect>) -> bool {
        if self.parent.is_none()
            && self.waiting.is_none()
            && state.connected()
            && !state.list_view()
            && let Some(child) = state.thread()
            && let Some(link) = state.task_parent()
            && parent_available(event, &link.thread)
        {
            self.request_parent(child, &link.thread, state.working(), effects);
        }
        match event {
            AgentEvent::Connected {
                resumed: Some(record), ..
            } => {
                *self = Self::default();
                self.open(record, effects);
            }
            AgentEvent::Resumed(r) | AgentEvent::Recovered(r) if state.thread() == Some(&r.thread) => {
                self.open(r, effects);
            }
            AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. }
                if let Some(link) = state.task_parent()
                    && let Some(selected) = threads.iter().find(|t| state.thread() == Some(&t.thread))
                    && selected.parent.as_ref().is_none_or(|p| p.task != link.task) =>
            {
                self.evidence = None;
                self.details = false;
                self.checking = false;
                self.again = false;
                return true;
            }
            AgentEvent::TaskEvidence { thread, evidence } => {
                if self.in_flight.as_deref() != Some(thread) {
                    return false;
                }
                self.in_flight = None;
                if !std::mem::take(&mut self.checking) {
                    return false;
                }
                if std::mem::take(&mut self.again) {
                    self.check(state, effects);
                    return true;
                }
                if state.thread() != Some(thread)
                    || state
                        .task_parent()
                        .is_none_or(|link| evidence.as_ref().is_some_and(|e| e.task != link.task))
                {
                    return true;
                }
                self.evidence = evidence.clone().map(Arc::from);
                effects.push(AgentEffect::ScrollToBottomIfNearBottom);
                return true;
            }
            AgentEvent::TaskParent { thread, parent } => return self.receive(state, thread, parent.as_deref()),
            AgentEvent::Connected { resumed: None, .. } if let Some(side) = state.side_draft() => {
                self.open_side(&side.thread, effects);
            }
            AgentEvent::Connected { resumed: None, .. } | AgentEvent::Disconnected => *self = Self::default(),
            AgentEvent::Lifecycle { thread, .. }
                if state.thread() == Some(thread)
                    || state.side_parent() == Some(thread)
                    || state.task_parent().is_some_and(|p| &p.thread == thread) =>
            {
                self.clear();
                return true;
            }
            _ => {
                if let Some(record) = self.parent.as_mut()
                    && event
                        .record_thread()
                        .is_some_and(|thread| record.thread() == Some(thread))
                {
                    return Arc::make_mut(record).apply(event.clone(), false);
                }
            }
        }
        false
    }
}

fn parent_available(event: &AgentEvent, parent: &str) -> bool {
    match event {
        AgentEvent::ThreadRestored(thread) => thread == parent,
        AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. } => {
            threads.iter().any(|row| row.thread == parent && !row.archived)
        }
        _ => false,
    }
}

fn assigned_task<'a>(
    parent: Option<&'a AgentState>,
    state: &AgentState,
    evidence: &DelegateEvidence,
) -> Option<&'a TaskSummary> {
    assignment(parent, state, evidence.assigned.turn).filter(|task| task.id == evidence.task)
}

/// The assignment a turn of the thread in front works on, from its parent's
/// record.
pub(super) fn assignment<'a>(parent: Option<&'a AgentState>, state: &AgentState, turn: u64) -> Option<&'a TaskSummary> {
    task_in_front(parent, state).filter(|task| task.child.as_ref().is_some_and(|child| child.turn == turn))
}

pub(super) fn may_have_evidence(parent: Option<&AgentState>, state: &AgentState) -> bool {
    let copied = copied_folder(parent, state).map(Path::new);
    state.task_parent().is_some_and(|link| {
        link.access.limited()
            || !link.independent
                && !task_in_front(parent, state).is_some_and(|task| reported_a_change(task, copied))
                && !edited_since_assigned(state, copied)
                && !gave_work_that_changed_files(state, copied)
    })
}

fn reported_a_change(task: &TaskSummary, copied: Option<&Path>) -> bool {
    let in_copied = |file: &Path| copied.is_some_and(|folder| file.starts_with(folder));
    let in_folder = |files: &[String], count: u32| {
        let mut named = files.iter().map(Path::new);
        count as usize > files.len() || named.any(|file| file.is_relative() || in_copied(file))
    };
    task.changes
        .as_ref()
        .is_some_and(|changes| in_folder(&changes.reported, changes.reported_count))
        || task
            .overlaps
            .iter()
            .any(|overlap| overlap.evidence == OverlapEvidence::Reported && in_folder(&overlap.files, overlap.count))
}

fn turns_that_count(state: &AgentState) -> &[Turn] {
    let turns = state.turns();
    if own_copy(state).is_some() {
        return turns;
    }
    let assigned = turns.iter().rposition(|turn| state.is_assignment(turn)).unwrap_or(0);
    &turns[assigned..]
}

fn gave_work_that_changed_files(state: &AgentState, copied: Option<&Path>) -> bool {
    turns_that_count(state)
        .iter()
        .flat_map(|turn| &turn.tasks)
        .any(|task| reported_a_change(task, copied))
}

pub(super) fn waits_for_delegates(parent: Option<&AgentState>, state: &AgentState) -> bool {
    task_in_front(parent, state).is_some_and(|task| {
        task.state.is_active() && task.delegates.as_ref().is_some_and(|delegates| delegates.awaited)
    })
}

fn answering_turn(
    parent: Option<&AgentState>,
    state: &AgentState,
    evidence: Option<&DelegateEvidence>,
    within: &Range<u64>,
) -> Option<u64> {
    let link = state.task_parent()?;
    let parent = parent.filter(|parent| parent.thread() == Some(&link.thread));
    parent
        .into_iter()
        .flat_map(AgentState::tasks)
        .filter_map(|task| task.child.as_ref())
        .filter(|child| state.thread() == Some(&child.thread))
        .map(|child| child.turn)
        .chain(evidence.map(|evidence| evidence.assigned.turn))
        .filter(|turn| within.contains(turn))
        .max()
}

pub(super) fn answer_name(
    parent: Option<&AgentState>,
    state: &AgentState,
    evidence: Option<&DelegateEvidence>,
    turn: &Turn,
) -> &'static str {
    let evidence = evidence.filter(|evidence| state.task_parent().is_some_and(|link| link.task == evidence.task));
    let assigned = |turn: &&Turn| state.is_assignment(turn);
    let (before, after) = state
        .turns()
        .split_at(state.turns().partition_point(|t| t.turn <= turn.turn));
    let from = before.iter().rfind(assigned).map_or(0, |turn| turn.turn);
    let next = after.iter().position(|turn| assigned(&turn)).unwrap_or(after.len());
    let unsure =
        after[..next].iter().any(|turn| turn.from_task) || turn.tasks.iter().any(|task| task.state.is_active());
    let within = from..after.get(next).map_or(u64::MAX, |turn| turn.turn);
    match answering_turn(parent, state, evidence, &within) {
        Some(answers) if answers == turn.turn => {
            let awaited = assignment(parent, state, turn.turn).is_some() && waits_for_delegates(parent, state);
            let open = task_in_front(parent, state).is_none()
                && !state.working()
                && evidence.is_some_and(|e| e.assigned.turn == turn.turn && e.outcome.is_active());
            if open || awaited {
                "Answer so far"
            } else {
                "Task answer"
            }
        }
        Some(_) if state.is_assignment(turn) => "Earlier answer",
        None if state.is_assignment(turn) && !unsure => "Task answer",
        _ if state.is_assignment(turn) || turn.from_task => "Answer",
        _ => "Follow-up",
    }
}

fn edited_since_assigned(state: &AgentState, copied: Option<&Path>) -> bool {
    let folder = state.cwd().map(Path::new);
    let in_copied = |act: &Act| copied.is_some() && act.may_have_edited(copied);
    turns_that_count(state)
        .iter()
        .flat_map(|turn| &turn.acts)
        .any(|act| act.state == ActState::Done && (act.may_have_edited(folder) || in_copied(act)))
}

pub(super) fn task_in_front<'a>(parent: Option<&'a AgentState>, state: &AgentState) -> Option<&'a TaskSummary> {
    let link = state.task_parent()?;
    let parent = parent.filter(|p| p.thread() == Some(&link.thread))?;
    let tasks = parent
        .turns()
        .iter()
        .find(|t| t.turn == link.turn)
        .map_or_else(|| parent.earlier_tasks(), |t| t.tasks.as_slice());
    tasks.iter().find(|t| {
        t.id == link.task
            && t.group == link.group
            && t.turn == link.turn
            && t.child.as_ref().is_some_and(|c| state.thread() == Some(&c.thread))
    })
}
