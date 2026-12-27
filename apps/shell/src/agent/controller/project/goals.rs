use super::{ProjectFormState, ProjectPanel};
use crate::agent::controller::{AgentEffect, FocusTarget, GoalAction, GoalTarget, GoalWords};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, GoalsEvent};
use crowbar_protocol::lever::{
    ChangeGoal, GOAL_VERSION, GoalChange, GoalPage, GoalRevision, GoalSource, GoalState, MAX_GOAL_BYTES, ProjectGoals,
};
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
    pub(crate) source: GoalSource,
    pub(crate) words: GoalWords,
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
            source,
            words: GoalWords {
                text,
                ..Default::default()
            },
        }
    }

    fn edit(current: &GoalRevision) -> Self {
        Self {
            target: Some(current.into()),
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
pub(crate) struct GoalsPanel {
    pub(crate) project: String,
    pub(crate) thread: String,
    pub(crate) rows: Arc<[GoalRevision]>,
    pub(crate) latest: Option<GoalSource>,
    pub(crate) edit: Option<GoalEdit>,
    pub(crate) history: Option<String>,
    pub(crate) idle: bool,
    pub(crate) error: Option<String>,
    pub(crate) retry: bool,
    pub(crate) ready: bool,
    selected: Option<GoalTarget>,
    pending: Option<Box<ChangeGoal>>,
    reading: Option<ProjectGoals>,
    incoming: Vec<GoalRevision>,
    session: u64,
    serial: u64,
}

fn show(effects: &mut Vec<AgentEffect>) {
    effects.push(AgentEffect::ProjectFormOpened);
    effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
}

impl GoalsPanel {
    pub(crate) fn saving(&self) -> bool {
        self.pending.is_some() && !self.retry
    }

    pub(crate) fn reading(&self) -> bool {
        self.reading.is_some()
    }

    pub(crate) fn can_change(&self) -> bool {
        self.ready && !self.reading() && self.pending.is_none() && self.history.is_none()
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        let target = self.selected.as_ref()?;
        self.rows
            .iter()
            .position(|row| row.goal == target.id && row.revision == target.revision)
    }

    pub(crate) fn current(&self) -> Option<&GoalRevision> {
        self.rows.get(self.selected()?)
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
            self.selected = self.rows.get(next).map(GoalTarget::from);
        }
    }

    fn clear_rows(&mut self) {
        self.ready = false;
        self.latest = None;
        self.rows = Arc::default();
        self.reading = None;
        self.incoming.clear();
    }

    fn read(&mut self, after: Option<u64>, effects: &mut Vec<AgentEffect>) {
        if self.saving() {
            return;
        }
        if after.is_none() {
            self.incoming.clear();
        }
        self.serial = self.serial.wrapping_add(1);
        let query = ProjectGoals {
            version: GOAL_VERSION,
            project: self.project.clone(),
            thread: self.thread.clone(),
            goal: self.history.clone(),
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
            self.clear_rows();
            self.error = Some("Could not confirm the conversation. Reopen the project.".into());
            return;
        }
        self.incoming.extend(page.goals);
        if page.next.is_some() {
            self.read(page.next, effects);
            return;
        }
        self.reading = None;
        self.rows = std::mem::take(&mut self.incoming).into();
        self.selected = self
            .rows
            .iter()
            .find(|row| {
                self.selected.as_ref().is_some_and(|target| {
                    target.id == row.goal && (self.history.is_none() || target.revision == row.revision)
                })
            })
            .or_else(|| self.rows.first())
            .map(GoalTarget::from);
        self.idle = page.idle;
        self.latest = page.latest;
        self.ready = true;
    }

    fn list(&mut self, effects: &mut Vec<AgentEffect>) {
        self.edit = None;
        self.history = None;
        self.error = None;
        self.clear_rows();
        self.read(None, effects);
        show(effects);
    }

    fn submit(&mut self, change: GoalChange, key: Option<String>, effects: &mut Vec<AgentEffect>) {
        let Some(key) = key else {
            self.error = Some("Could not prepare this save. Reopen the drawer and try again.".into());
            return;
        };
        self.error = None;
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
            self.retry = false;
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ChangeGoal(request.clone())));
        }
    }

    fn act(
        &mut self,
        action: GoalAction,
        key: impl FnOnce() -> Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        match action {
            GoalAction::Back if self.pending.is_none() && (self.edit.is_some() || self.history.is_some()) => {
                self.list(effects)
            }
            GoalAction::Retry if self.ready && self.retry => self.send(effects),
            GoalAction::Reload if !self.saving() => {
                self.error = None;
                self.read(None, effects);
            }
            GoalAction::Step { up } if self.edit.is_none() => self.step(up),
            GoalAction::Select(target)
                if self.edit.is_none() && self.rows.iter().any(|r| GoalTarget::from(r) == target) =>
            {
                self.selected = Some(target);
            }
            _ if !self.can_change() => return false,
            GoalAction::Save(words) => {
                if self.conflict().is_some() {
                    return false;
                }
                let Some(edit) = &mut self.edit else { return false };
                edit.words = words;
                if edit.words.text.trim().is_empty() {
                    self.error = Some("Write what you want to accomplish.".into());
                } else {
                    let change = edit.change();
                    self.submit(change, key(), effects);
                }
            }
            _ if self.edit.is_some() => return false,
            GoalAction::Add(turn) => {
                let Some(source) = self.latest.clone().filter(|s| s.turn == turn) else {
                    return false;
                };
                self.edit = Some(GoalEdit::new(source));
                self.error = None;
                show(effects);
            }
            GoalAction::Edit(target) => {
                let Some(row) = self
                    .current()
                    .filter(|r| GoalTarget::from(*r) == target && r.state == GoalState::Open)
                else {
                    return false;
                };
                self.edit = Some(GoalEdit::edit(row));
                self.error = None;
                show(effects);
            }
            GoalAction::History(target) if self.selected.as_ref() == Some(&target) => {
                self.history = Some(target.id);
                self.error = None;
                self.selected = None;
                self.clear_rows();
                self.read(None, effects);
                show(effects);
            }
            GoalAction::Finish(target)
                if self.idle
                    && self.selected.as_ref() == Some(&target)
                    && self.current().is_some_and(|r| r.state == GoalState::Open) =>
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

    fn hear(&mut self, event: GoalsEvent, effects: &mut Vec<AgentEffect>) {
        match event {
            GoalsEvent::Page(page) => self.page(page, effects),
            GoalsEvent::Changed { project, thread } if self.project == project && self.thread == thread => {
                self.read(None, effects);
            }
            GoalsEvent::Saved(saved)
                if saved.version == GOAL_VERSION
                    && self.project == saved.project
                    && self.thread == saved.thread
                    && self.pending.as_ref().is_some_and(|p| p.key == saved.key) =>
            {
                self.pending = None;
                self.retry = false;
                self.selected = Some(GoalTarget::from(&saved.goal));
                self.list(effects);
            }
            GoalsEvent::Refused { request, message } if self.pending.as_ref().is_some_and(|p| p.key == request) => {
                self.pending = None;
                self.retry = false;
                self.error = Some(message);
                self.read(None, effects);
                effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
            }
            GoalsEvent::Refused { request, message }
                if self.reading.as_ref().and_then(|q| q.request.as_ref()) == Some(&request) =>
            {
                self.clear_rows();
                self.error = Some(message);
            }
            _ => return,
        }
        effects.push(AgentEffect::NotifyDrawer);
    }
}

impl ProjectFormState {
    pub(crate) fn goals(&self) -> Option<&GoalsPanel> {
        match &self.panel {
            ProjectPanel::Goals(goals) => Some(goals),
            _ => None,
        }
    }

    pub(in crate::agent::controller) fn goal_action(
        &mut self,
        action: GoalAction,
        state: &AgentState,
        key: impl FnOnce() -> Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some((project, thread)) = goal_conversation(state, self).filter(|_| state.connected()) else {
            return false;
        };
        if action.opens() {
            let edit = if let GoalAction::Record { thread: source, turn } = action {
                let Some(message) = goal_message(state, turn).filter(|_| source == thread) else {
                    return false;
                };
                Some(GoalEdit::new(message))
            } else {
                None
            };
            self.goal_sequence = self.goal_sequence.wrapping_add(1);
            let mut panel = GoalsPanel {
                project: project.into(),
                thread: thread.into(),
                edit,
                session: self.goal_sequence,
                ..Default::default()
            };
            panel.read(None, effects);
            self.open(ProjectPanel::Goals(Box::new(panel)), effects);
            return true;
        }
        let ProjectPanel::Goals(goals) = &mut self.panel else {
            return false;
        };
        if goals.project != project || goals.thread != thread {
            return false;
        }
        goals.act(action, key, effects)
    }

    pub(in crate::agent::controller) fn goal_request(&self, request: &str) -> bool {
        request.starts_with("goals-")
            || self
                .goals()
                .is_some_and(|panel| panel.pending.as_ref().is_some_and(|p| p.key == request))
    }

    pub(in crate::agent::controller) fn hear_goals(
        &mut self,
        event: GoalsEvent,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) {
        self.check_goals(state, false, effects);
        if state.connected()
            && let ProjectPanel::Goals(panel) = &mut self.panel
        {
            panel.hear(event, effects);
        }
    }

    pub(in crate::agent::controller) fn check_goals(
        &mut self,
        state: &AgentState,
        refresh: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let owner = goal_conversation(state, self);
        let ProjectPanel::Goals(panel) = &mut self.panel else {
            return;
        };
        if !state.connected() {
            panel.clear_rows();
            panel.retry = panel.pending.is_some();
            panel.error = Some("Lever disconnected. Check your goals after it reconnects.".into());
        } else if owner != Some((&panel.project, &panel.thread)) {
            self.close();
            effects.push(AgentEffect::Focus(if state.list_view() {
                FocusTarget::Surface
            } else {
                FocusTarget::Composer
            }));
        } else if refresh {
            if !panel.ready {
                panel.error = None;
            }
            panel.read(None, effects);
        } else {
            return;
        }
        effects.push(AgentEffect::NotifyDrawer);
    }
}
