mod drafts;
mod inspection;
mod paired;
pub(crate) use drafts::GoalDrafts;
pub(crate) use paired::{PairedForm, PairedStep};

use super::ProjectFormState;
use crate::agent::controller::{
    AgentEffect, FocusTarget, GoalAction, GoalPasteErrors, GoalPlace, GoalTarget, GoalWords, PairedGoalAction,
};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, CopyResponse, GoalsEvent, next_history_request};
use crowbar_protocol::lever::{
    ChangeGoal, GOAL_VERSION, GoalChange, GoalPage, GoalRevision, GoalSource, GoalState, GoalStatus, MAX_GOAL_BYTES,
    OpenGoalSource, ProjectGoals, ProjectQueue, order_goals,
};
use std::collections::BTreeMap;
use std::sync::Arc;

pub(crate) fn goal_conversation<'a>(state: &'a AgentState, project: &ProjectFormState) -> Option<(&'a str, &'a str)> {
    let row = state.open_thread_summary()?;
    let id = row.project.as_deref()?;
    (row.conversation
        && !row.archived
        && !state.in_side()
        && row.side.is_none()
        && row.parent.is_none()
        && row.project_choices.is_empty()
        && project.get(id).is_some_and(|p| p.archive.is_none()))
    .then_some((id, row.thread.as_str()))
}

pub(crate) fn goal_message(state: &AgentState, turn: u64) -> Option<GoalSource> {
    let row = state.turns().iter().find(|t| t.turn == turn)?;
    if row.from_harness || row.from_wait || row.from_task || row.assignment || row.sender.is_some() {
        return None;
    }
    let end = row.message.floor_char_boundary(MAX_GOAL_BYTES);
    Some(GoalSource {
        turn,
        message: row.message[..end].into(),
        shortened: row.cut_message.is_some() || end < row.message.len(),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GoalEdit {
    pub(crate) target: Option<GoalTarget>,
    pub(crate) correct: bool,
    pub(crate) source: GoalSource,
    pub(crate) words: GoalWords,
    pub(crate) paste_errors: GoalPasteErrors,
    changed: bool,
}

impl GoalEdit {
    fn new(source: GoalSource) -> Self {
        let text = if source.shortened {
            String::new()
        } else {
            source.message.clone()
        };
        Self {
            target: None,
            correct: false,
            changed: false,
            paste_errors: Default::default(),
            source,
            words: GoalWords {
                text,
                ..Default::default()
            },
        }
    }

    fn edit(current: &GoalRevision, correct: bool) -> Self {
        Self {
            target: Some(current.into()),
            correct,
            changed: false,
            paste_errors: Default::default(),
            source: GoalSource {
                turn: current.turn,
                message: current.source.clone(),
                shortened: false,
            },
            words: GoalWords {
                text: current.text.clone(),
                done_when: current.done_when.clone().unwrap_or_default(),
                stop_when: current.stop_when.clone().unwrap_or_default(),
            },
        }
    }

    fn replace(&mut self, words: GoalWords) {
        self.changed |= self.words != words;
        self.words = words;
    }

    fn needs_paste_correction(&self) -> bool {
        self.paste_errors.iter().any(Option::is_some)
    }

    fn confirmed(&self, rows: &[GoalRevision], source: Option<&GoalSource>) -> bool {
        if let Some(target) = &self.target {
            rows.iter()
                .any(|row| row.goal == target.id && row.turn == self.source.turn && row.source == self.source.message)
        } else {
            source.is_some_and(|current| {
                current.turn == self.source.turn
                    && (current.message == self.source.message
                        || (self.source.shortened && current.message.starts_with(&self.source.message)))
            })
        }
    }

    fn change(&self) -> GoalChange {
        let GoalWords {
            text,
            done_when,
            stop_when,
        } = self.words.clone();
        match &self.target {
            None => GoalChange::Add {
                turn: self.source.turn,
                text,
                done_when: (!done_when.is_empty()).then_some(done_when),
                stop_when: (!stop_when.is_empty()).then_some(stop_when),
            },
            Some(target) if self.correct => GoalChange::Correct {
                goal: target.id.clone(),
                expected_revision: target.revision,
                text,
                done_when: Some(done_when),
                stop_when: Some(stop_when),
            },
            Some(target) => GoalChange::Edit {
                goal: target.id.clone(),
                expected_revision: target.revision,
                text,
                done_when: Some(done_when),
                stop_when: Some(stop_when),
            },
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Listing {
    capacity: Option<Box<ProjectQueue>>,
    retried: bool,
    rows: Vec<GoalRevision>,
    status: BTreeMap<String, GoalStatus>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct GoalsPanel {
    pub(crate) project: String,
    pub(crate) thread: String,
    pub(crate) rows: Arc<[GoalRevision]>,
    pub(crate) status: Arc<BTreeMap<String, GoalStatus>>,
    pub(crate) destination: Option<String>,
    pub(in crate::agent::controller) inspection: Option<String>,
    pub(crate) restored: Option<(u64, Box<GoalPlace>)>,
    opening: Option<(u64, Box<GoalPlace>)>,
    pub(crate) capacity: Option<Arc<ProjectQueue>>,
    pub(crate) latest: Option<GoalSource>,
    pub(crate) edit: Option<GoalEdit>,
    pub(crate) paired: Option<Box<PairedForm>>,
    pub(crate) history: Option<String>,
    pub(crate) idle: bool,
    pub(crate) session_jobs: bool,
    pub(crate) unmatched_helpers: u32,
    pub(crate) error: Option<String>,
    pub(crate) retry: bool,
    pub(crate) ready: bool,
    selected: Option<GoalTarget>,
    opening_goal: Option<String>,
    pending: Option<Box<ChangeGoal>>,
    reading: Option<ProjectGoals>,
    incoming: Arc<Listing>,
    dirty: bool,
    session: u64,
    serial: u64,
}

fn show(effects: &mut Vec<AgentEffect>) {
    effects.push(AgentEffect::ProjectFormOpened);
    effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
}

impl GoalsPanel {
    pub(super) fn open(
        project: &str,
        thread: &str,
        source: Option<GoalSource>,
        selected: Option<String>,
        session: u64,
        drafts: &mut GoalDrafts,
        effects: &mut Vec<AgentEffect>,
    ) -> Self {
        let mut panel = Self {
            project: project.into(),
            thread: thread.into(),
            session,
            ..Default::default()
        };
        if selected.is_some() {
            panel.opening_goal = selected;
        } else {
            drafts.open(&mut panel, source);
        }
        panel.read(None, effects);
        panel
    }

    pub(super) fn restore(
        project: String,
        thread: String,
        place: Box<GoalPlace>,
        session: u64,
        effects: &mut Vec<AgentEffect>,
    ) -> Self {
        let mut panel = Self {
            project,
            thread,
            session,
            history: place.history.then(|| place.target.id.clone()),
            selected: Some(place.target.clone()),
            restored: Some((session, place)),
            ..Default::default()
        };
        panel.read(None, effects);
        panel
    }

    pub(in crate::agent::controller) fn opening(&self, request: u64) -> bool {
        self.opening.as_ref().is_some_and(|(key, _)| *key == request)
    }

    pub(in crate::agent::controller) fn take_link(&mut self) -> Option<Box<GoalPlace>> {
        let (_, place) = self.opening.take()?;
        self.shows(&place).then_some(place)
    }

    pub(in crate::agent::controller) fn stale(&mut self, effects: &mut Vec<AgentEffect>) {
        self.error = Some("This link is no longer available. Check the current goal.".into());
        self.refresh(effects);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn shows(&self, place: &GoalPlace) -> bool {
        self.ready
            && self.pending.is_none()
            && self.edit.is_none()
            && self.history.is_some() == place.history
            && self.current().is_some_and(|row| {
                place.target.matches(row) && place.link.available(&self.thread, row, self.status.get(&row.goal))
            })
    }

    fn follow(&mut self, place: Box<GoalPlace>, effects: &mut Vec<AgentEffect>) {
        if !self.shows(&place) {
            self.stale(effects);
            return;
        }
        let request = next_history_request();
        let query = OpenGoalSource {
            version: GOAL_VERSION,
            project: self.project.clone(),
            thread: self.thread.clone(),
            goal: place.target.id.clone(),
            revision: place.target.revision,
            link: place.link.clone(),
            request,
        };
        self.error = None;
        self.opening = Some((request, place));
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::OpenGoalSource(Box::new(
            query,
        ))));
    }

    pub(super) fn waiting_for(&self, request: &str) -> bool {
        self.pending.as_ref().is_some_and(|p| p.key == request)
    }

    pub(super) fn disconnect(&mut self, effects: &mut Vec<AgentEffect>) {
        if let Some(form) = &mut self.paired {
            if matches!(form.step, PairedStep::Machines(_)) {
                self.paired = None;
            } else {
                form.pending = None;
            }
        }
        self.clear_rows(effects);
        self.retry = self.pending.is_some();
        self.error = Some("Lever disconnected. Check your goals after it reconnects.".into());
    }

    pub(super) fn refresh(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.reading() {
            self.dirty = true;
            return;
        }
        if !self.ready {
            self.error = None;
        }
        self.read(None, effects);
    }

    pub(crate) fn back(&self) -> bool {
        self.ready && (self.edit.is_some() || self.history.is_some() || self.paired.is_some()) && self.pending.is_none()
    }

    pub(crate) fn editing(&self) -> bool {
        self.ready && self.edit.is_some() && self.pending.is_none()
    }

    pub(crate) fn saving(&self) -> bool {
        self.pending.is_some() && !self.retry
    }

    pub(crate) fn reading(&self) -> bool {
        self.reading.is_some()
    }

    pub(crate) fn can_stop(&self) -> bool {
        self.ready && self.pending.is_none() && self.history.is_none() && self.edit.is_none()
    }

    pub(crate) fn can_change(&self) -> bool {
        self.ready && self.pending.is_none() && self.history.is_none() && (!self.reading() || self.edit.is_some())
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        let target = self.selected.as_ref()?;
        self.rows.iter().position(|row| target.matches(row))
    }

    pub(crate) fn current(&self) -> Option<&GoalRevision> {
        self.rows.get(self.selected()?)
    }

    pub(crate) fn retry_transition(&self) -> Option<(&'static str, u64, &GoalRevision)> {
        let (action, id, revision) = match &self.pending.as_ref()?.change {
            GoalChange::Stop {
                goal,
                expected_revision,
            } => ("Stop", goal, expected_revision),
            GoalChange::Resume {
                goal,
                expected_revision,
            } => ("Resume", goal, expected_revision),
            GoalChange::Finish {
                goal,
                expected_revision,
            } => ("Finish", goal, expected_revision),
            GoalChange::Reopen {
                goal,
                expected_revision,
            } => ("Reopen", goal, expected_revision),
            _ => return None,
        };
        let goal = self.rows.iter().find(|row| row.goal == *id)?;
        Some((action, *revision, goal))
    }

    pub(crate) fn conflict(&self) -> Option<&GoalRevision> {
        let target = self.edit.as_ref()?.target.as_ref()?;
        self.rows
            .iter()
            .find(|r| r.goal == target.id && r.revision != target.revision)
    }

    fn step(&mut self, up: bool) {
        if let Some(at) = self.selected() {
            let next = if up {
                at.saturating_sub(1)
            } else {
                (at + 1).min(self.rows.len() - 1)
            };
            if at != next && self.pending.is_none() {
                self.error = None;
            }
            self.selected = self.rows.get(next).map(GoalTarget::from);
        } else if !self.rows.is_empty() && self.opening_goal.take().is_some() {
            self.error = None;
            self.selected = if up { self.rows.last() } else { self.rows.first() }.map(GoalTarget::from);
        }
    }

    pub(super) fn files_edited(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.destination.is_some() {
            self.cancel_inspection(effects);
            self.destination = Some("Review the result to check the current files.".into());
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(super) fn inspected(
        &mut self,
        key: &str,
        result: Result<CopyResponse, String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.inspection.as_deref() == Some(key) {
            self.inspection = None;
            self.destination = Some(
                result
                    .ok()
                    .and_then(|result| self.application()?.summary(&result))
                    .unwrap_or_else(|| "Couldn’t verify the destination. Review the saved result.".into()),
            );
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    fn application(&self) -> Option<inspection::Application<'_>> {
        let goal = self.current()?;
        let status = self.status.get(&goal.goal)?;
        Some(inspection::Application {
            project: &self.project,
            thread: &self.thread,
            goal,
            saved: status.integration.as_ref()?,
            tasks: &status.tasks,
        })
    }

    fn cancel_inspection(&mut self, effects: &mut Vec<AgentEffect>) {
        if let Some(key) = self.inspection.take() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::CancelIntegration(key)));
        }
        self.destination = None;
    }

    fn inspect(&mut self, effects: &mut Vec<AgentEffect>) {
        self.cancel_inspection(effects);
        let Some(application) = self.application().filter(|_| self.can_change() && self.edit.is_none()) else {
            return;
        };
        let request = application.request();
        self.serial = self.serial.wrapping_add(1);
        let key = format!("goal-result-{}-{}", self.session, self.serial);
        self.inspection = Some(key.clone());
        self.destination = Some("Checking the destination…".into());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Integrate {
            key,
            request: Box::new(request),
        }));
    }

    fn clear_rows(&mut self, effects: &mut Vec<AgentEffect>) {
        self.cancel_inspection(effects);
        self.ready = false;
        self.capacity = None;
        self.session_jobs = false;
        self.unmatched_helpers = 0;
        self.latest = None;
        self.rows = Arc::default();
        self.status = Arc::default();
        self.opening = None;
        self.reading = None;
        self.incoming = Arc::default();
    }

    fn read(&mut self, after: Option<u64>, effects: &mut Vec<AgentEffect>) {
        if self.saving() {
            return;
        }
        if after.is_none() {
            self.cancel_inspection(effects);
            self.incoming = Arc::default();
            self.dirty = false;
        }
        self.serial = self.serial.wrapping_add(1);
        let query = ProjectGoals {
            version: GOAL_VERSION,
            project: self.project.clone(),
            thread: self.thread.clone(),
            goal: self.history.clone(),
            source_turn: self
                .edit
                .as_ref()
                .filter(|edit| edit.target.is_none())
                .map(|edit| edit.source.turn),
            after,
            request: Some(format!("goals-{}-{}", self.session, self.serial)),
        };
        self.reading = Some(query.clone());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::ProjectGoals(query)));
    }

    fn page(&mut self, page: GoalPage, effects: &mut Vec<AgentEffect>) {
        let Some(query) = self.reading.as_ref().filter(|query| query.request == page.request) else {
            return;
        };
        if page.version != GOAL_VERSION
            || query.project != page.project
            || query.thread != page.thread
            || query.goal != page.goal
            || page.next.is_some_and(|next| next <= query.after.unwrap_or_default())
        {
            self.clear_rows(effects);
            self.error = Some("Could not confirm the conversation. Reopen the project.".into());
            return;
        }
        if query.after.is_some() && page.capacity != self.incoming.capacity {
            if self.incoming.retried && !self.dirty {
                self.clear_rows(effects);
                self.error = Some("Project work changed while reading its status. Reopen Goals.".into());
            } else {
                self.read(None, effects);
                Arc::make_mut(&mut self.incoming).retried = true;
            }
            return;
        }
        let incoming = Arc::make_mut(&mut self.incoming);
        incoming.capacity = page.capacity;
        incoming.rows.extend(page.goals);
        if self.history.is_none() {
            incoming.status.extend(page.status);
        }
        if page.next.is_some() {
            self.read(page.next, effects);
            return;
        }
        self.reading = None;
        let Listing {
            mut rows,
            status,
            capacity,
            ..
        } = Arc::unwrap_or_clone(std::mem::take(&mut self.incoming));
        if self.history.is_none() {
            order_goals(&mut rows, &status);
        }
        self.rows = rows.into();
        self.status = Arc::new(status);
        self.selected = if let Some(id) = &self.opening_goal {
            let selected = self.rows.iter().find(|row| &row.goal == id).map(GoalTarget::from);
            if selected.is_some() {
                self.opening_goal = None;
                self.error = None;
            } else {
                self.error = Some("That goal is unavailable in this conversation.".into());
            }
            selected
        } else {
            self.rows
                .iter()
                .find(|row| {
                    self.selected.as_ref().is_some_and(|target| {
                        target.id == row.goal && (self.history.is_none() || target.revision == row.revision)
                    })
                })
                .or_else(|| self.rows.first())
                .map(GoalTarget::from)
        };
        self.idle = page.idle;
        self.capacity = capacity.map(Arc::from);
        self.session_jobs = page.session_jobs;
        self.unmatched_helpers = page.unmatched_helpers;
        self.latest = page.latest;
        let lost_source = self
            .edit
            .as_ref()
            .is_some_and(|edit| !edit.confirmed(&self.rows, page.source.as_ref()));
        let lost_goal = self.pending.as_ref().is_some_and(|pending| match &pending.change {
            GoalChange::Stop { goal, .. }
            | GoalChange::Resume { goal, .. }
            | GoalChange::Finish { goal, .. }
            | GoalChange::Reopen { goal, .. } => !self.rows.iter().any(|row| row.goal == *goal),
            _ => false,
        });
        let returning = !self.ready && (self.edit.is_some() || self.paired.is_some()) && self.pending.is_none();
        self.ready = true;
        if lost_source || lost_goal {
            self.edit = None;
            self.pending = None;
            self.retry = false;
            self.error = Some("The goal or its original message is no longer available.".into());
            show(effects);
        } else if returning {
            show(effects);
        }
        if self.dirty {
            self.read(None, effects);
        } else {
            self.inspect(effects);
        }
    }

    fn list(&mut self, effects: &mut Vec<AgentEffect>) {
        self.edit = None;
        self.history = None;
        self.error = None;
        self.clear_rows(effects);
        self.read(None, effects);
        show(effects);
    }

    fn begin(&mut self, edit: GoalEdit, drafts: &mut GoalDrafts, effects: &mut Vec<AgentEffect>) {
        drafts.begin(self, edit);
        if self.pending.is_some() {
            self.clear_rows(effects);
            self.read(None, effects);
        }
        show(effects);
    }

    fn submit(&mut self, change: GoalChange, key: Option<String>, effects: &mut Vec<AgentEffect>) {
        let Some(key) = key else {
            self.error = Some("Could not prepare this save. Reopen the drawer and try again.".into());
            return;
        };
        self.pending = Some(Box::new(ChangeGoal {
            version: GOAL_VERSION,
            project: self.project.clone(),
            thread: self.thread.clone(),
            key,
            change,
        }));
        self.send(effects);
    }

    fn send(&mut self, effects: &mut Vec<AgentEffect>) {
        if let Some(request) = &self.pending {
            self.error = None;
            self.reading = None;
            self.incoming = Arc::default();
            self.retry = false;
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ChangeGoal(request.clone())));
        }
    }

    pub(super) fn act(
        &mut self,
        action: GoalAction,
        key: impl FnOnce() -> Option<String>,
        drafts: &mut GoalDrafts,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        self.opening = None;
        self.restored = None;
        match action {
            GoalAction::Paired(pick) => {
                let (goal, task) = match pick {
                    PairedGoalAction::SendTo(goal) => (goal, None),
                    PairedGoalAction::Reconnect(goal, task) => (goal, Some(task)),
                    _ => return self.paired_action(pick, key, effects),
                };
                let Some(current) = self.current().filter(|row| goal.matches(row)) else {
                    return false;
                };
                if !self.can_change()
                    || self.edit.is_some()
                    || self.paired.is_some()
                    || (task.is_none() && current.state != GoalState::Open)
                {
                    return false;
                }
                return self.open_paired(goal, current.turn, task, effects);
            }
            GoalAction::Back if self.paired.is_some() => {
                drafts.put_away(self, false);
                self.paired = None;
                self.list(effects);
            }
            GoalAction::Reload if !self.saving() => {
                self.error = None;
                self.read(None, effects);
            }
            _ if self.paired.is_some() => return false,
            GoalAction::Follow(place) if self.edit.is_none() => self.follow(place, effects),
            GoalAction::Back if self.back() => {
                drafts.put_away(self, false);
                self.list(effects);
            }
            GoalAction::Cancel if self.editing() => self.list(effects),
            GoalAction::Typed(words, paste_errors) if self.editing() => {
                if let Some(edit) = &mut self.edit {
                    edit.replace(words);
                    edit.paste_errors = paste_errors;
                }
            }
            GoalAction::Retry if self.ready && self.retry => self.send(effects),
            GoalAction::Step { up } if self.edit.is_none() => {
                self.step(up);
                self.inspect(effects);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            GoalAction::Select(target) if self.edit.is_none() && self.rows.iter().any(|r| target.matches(r)) => {
                if self.opening_goal.take().is_some()
                    || (self.pending.is_none() && self.selected.as_ref() != Some(&target))
                {
                    self.error = None;
                }
                self.selected = Some(target);
                self.inspect(effects);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            GoalAction::Stop(target)
                if self.can_stop()
                    && self
                        .current()
                        .is_some_and(|row| target.matches(row) && row.state == GoalState::Open) =>
            {
                self.submit(
                    GoalChange::Stop {
                        goal: target.id,
                        expected_revision: target.revision,
                    },
                    key(),
                    effects,
                );
            }
            _ if !self.can_change() => return false,
            GoalAction::Save(words) => {
                if self.conflict().is_some() {
                    return false;
                }
                let Some(edit) = &mut self.edit else { return false };
                if edit.needs_paste_correction() {
                    return false;
                }
                edit.replace(words);
                if edit.words.text.trim().is_empty() {
                    self.error = Some("Write what you want to accomplish.".into());
                } else {
                    let change = edit.change();
                    self.submit(change, key(), effects);
                }
            }
            _ if self.edit.is_some() => return false,
            GoalAction::Resume if drafts.resume(self) => {
                self.clear_rows(effects);
                self.read(None, effects);
                show(effects);
            }
            GoalAction::Add(turn) => {
                let Some(source) = self.latest.clone().filter(|s| s.turn == turn) else {
                    return false;
                };
                self.begin(GoalEdit::new(source), drafts, effects);
            }
            GoalAction::Edit(ref target) | GoalAction::Correct(ref target) => {
                let Some(row) = self
                    .current()
                    .filter(|r| target.matches(r) && r.state == GoalState::Open)
                else {
                    return false;
                };
                self.begin(
                    GoalEdit::edit(row, matches!(action, GoalAction::Correct(_))),
                    drafts,
                    effects,
                );
            }
            GoalAction::History(target) if self.selected.as_ref() == Some(&target) => {
                self.history = Some(target.id);
                self.error = None;
                self.selected = None;
                self.clear_rows(effects);
                self.read(None, effects);
                show(effects);
            }
            GoalAction::ResumeWork(target)
                if self
                    .current()
                    .is_some_and(|row| target.matches(row) && row.state == GoalState::Stopped) =>
            {
                self.submit(
                    GoalChange::Resume {
                        goal: target.id,
                        expected_revision: target.revision,
                    },
                    key(),
                    effects,
                );
            }
            GoalAction::Finish(target)
                if self.idle
                    && self.selected.as_ref() == Some(&target)
                    && self
                        .current()
                        .is_some_and(|r| r.state == GoalState::Open && r.scope.is_none()) =>
            {
                self.submit(
                    GoalChange::Finish {
                        goal: target.id,
                        expected_revision: target.revision,
                    },
                    key(),
                    effects,
                );
            }
            GoalAction::Reopen(target)
                if self.idle
                    && self.selected.as_ref() == Some(&target)
                    && self.current().is_some_and(|r| r.state == GoalState::Finished) =>
            {
                self.submit(
                    GoalChange::Reopen {
                        goal: target.id,
                        expected_revision: target.revision,
                    },
                    key(),
                    effects,
                );
            }
            _ => return false,
        }
        true
    }

    pub(super) fn hear(&mut self, event: GoalsEvent, effects: &mut Vec<AgentEffect>) {
        match event {
            GoalsEvent::Paired { serial, result } => {
                if self.paired_answer(serial, result, effects) {
                    self.refresh(effects);
                    show(effects);
                }
            }
            GoalsEvent::Page(page) => self.page(*page, effects),
            GoalsEvent::Changed { project, thread, .. } if self.project == project && self.thread == thread => {
                self.refresh(effects);
            }
            GoalsEvent::Saved(saved)
                if saved.version == GOAL_VERSION
                    && self.project == saved.project
                    && self.thread == saved.thread
                    && self.waiting_for(&saved.key) =>
            {
                self.pending = None;
                self.retry = false;
                self.selected = Some(GoalTarget::from(&saved.goal));
                self.list(effects);
            }
            GoalsEvent::Failed {
                request,
                message,
                unconfirmed,
            } if self.waiting_for(&request) => {
                if !unconfirmed {
                    self.pending = None;
                }
                self.retry = unconfirmed;
                self.clear_rows(effects);
                self.error = Some(message);
                self.read(None, effects);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            GoalsEvent::Failed { request, message, .. }
                if self.reading.as_ref().and_then(|q| q.request.as_ref()) == Some(&request) =>
            {
                self.clear_rows(effects);
                self.error = Some(message);
            }
            _ => return,
        }
        effects.push(AgentEffect::NotifyDrawer);
    }
}
