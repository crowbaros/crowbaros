// SPDX-License-Identifier: MIT
use super::AgentState;
use crate::agent::types::{AgentCommand, AgentEvent, TurnState};
use crowbar_protocol::lever::{ChangeDetail, ChangeSummary, ChangedFile};
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

#[derive(Clone, Debug)]
pub(crate) enum ChangeRead<T> {
    Loading,
    Ready(Arc<T>),
    Unavailable,
}

impl<T> ChangeRead<T> {
    fn complete(&mut self, value: Option<T>) -> bool {
        if !matches!(self, Self::Loading) {
            return false;
        }
        *self = value.map_or(Self::Unavailable, |v| Self::Ready(Arc::new(v)));
        true
    }
}

#[derive(Clone, Copy, Debug, Default)]
enum Previous {
    #[default]
    Idle,
    Reading {
        pages_left: u8,
    },
    Gap,
}

#[derive(Clone, Debug)]
pub(crate) struct OpenChanges {
    pub(crate) summary: ChangeSummary,
    pub(crate) thread: String,
    pub(crate) turn: u64,
    previous: Previous,
    pub(crate) files: ChangeRead<Vec<ChangedFile>>,
    pub(crate) diff: Option<(u32, ChangeRead<String>)>,
}

impl OpenChanges {
    pub(super) fn request_previous(&mut self) {
        self.previous = Previous::Reading { pages_left: 4 };
    }

    pub(crate) fn previous_notice(&self, state: &AgentState) -> Option<String> {
        if !matches!(self.previous, Previous::Gap) {
            return None;
        }
        Some(match state.earlier_before() {
            Some(first) => format!("No comparisons saved for turns {first}–{}.", self.turn - 1),
            None => "No earlier comparisons saved.".into(),
        })
    }

    pub(super) fn stale(&self, state: &AgentState, event: &AgentEvent) -> bool {
        match event {
            AgentEvent::Connected { .. }
            | AgentEvent::Disconnected
            | AgentEvent::Resumed(_)
            | AgentEvent::Recovered(_) => true,
            AgentEvent::Lifecycle { thread, .. } | AgentEvent::ProjectMade { thread, .. } => self.thread == *thread,
            AgentEvent::ThreadUpdated {
                thread, cwd: Some(cwd), ..
            } => self.thread == *thread && state.cwd() != Some(cwd),
            AgentEvent::TurnChanges { thread, turn, changes } => {
                self.thread == *thread && self.turn == *turn && self.summary != *changes
            }
            _ => false,
        }
    }

    pub(super) fn receive(&mut self, file: Option<u32>, files: Option<Vec<ChangedFile>>, diff: Option<String>) -> bool {
        match file {
            None => self
                .files
                .complete(files.filter(|list| list.len() == self.summary.files as usize)),
            Some(index) => self
                .diff
                .as_mut()
                .is_some_and(|(open, read)| *open == index && read.complete(diff)),
        }
    }
}

#[derive(Debug)]
pub(super) struct Unfolded {
    pub(super) expanded_acts: HashSet<String>,
    pub(super) whole_acts: HashSet<String>,
    pub(super) expanded_context: HashSet<u64>,
    pub(super) opened_turns: HashSet<u64>,
    pub(super) changes: Option<OpenChanges>,
    pub(super) expanded_subagents: HashSet<String>,
    pub(super) folded_subagent_groups: HashSet<u64>,
    pub(super) review_groups: HashMap<String, bool>,
    pub(super) side_choices: Option<usize>,
    pub(super) waits_folded: bool,
    /// The thread's header shows its menu of further actions.
    pub(super) header_menu: bool,
}

impl Unfolded {
    pub(super) fn new() -> Self {
        Self {
            expanded_acts: HashSet::new(),
            whole_acts: HashSet::new(),
            expanded_context: HashSet::new(),
            opened_turns: HashSet::new(),
            changes: None,
            expanded_subagents: HashSet::new(),
            folded_subagent_groups: HashSet::new(),
            review_groups: HashMap::new(),
            side_choices: None,
            waits_folded: false,
            header_menu: false,
        }
    }

    pub(super) fn fold_all(&mut self) {
        self.expanded_acts.clear();
        self.whole_acts.clear();
        self.expanded_context.clear();
        self.opened_turns.clear();
        self.changes = None;
        self.expanded_subagents.clear();
        self.folded_subagent_groups.clear();
        self.side_choices = None;
        self.waits_folded = false;
        self.header_menu = false;
    }

    pub(super) fn earlier_changes(&mut self, state: &AgentState) -> Option<AgentCommand> {
        let view = self.changes.as_mut()?;
        let Previous::Reading { pages_left } = std::mem::take(&mut view.previous) else {
            return None;
        };
        if let Some(turn) = state.change_turns().rev().find(|t| t.turn < view.turn) {
            let thread = view.thread.clone();
            return self.toggle_changes(state, thread, turn.turn, None);
        }
        if pages_left > 1
            && let Some(before) = state.earlier_before()
        {
            view.previous = Previous::Reading {
                pages_left: pages_left - 1,
            };
            return Some(AgentCommand::EarlierTurns {
                thread: view.thread.clone(),
                before,
            });
        }
        view.previous = Previous::Gap;
        None
    }

    pub(super) fn toggle_changes(
        &mut self,
        state: &AgentState,
        thread: String,
        turn: u64,
        file: Option<u32>,
    ) -> Option<AgentCommand> {
        if !state.connected() || state.list_view() || state.thread() != Some(&thread) {
            return None;
        }
        let record = state.turns().iter().find(|t| t.turn == turn)?;
        let summary = record.changes?;
        if record.state == TurnState::Working {
            return None;
        }
        let open = self.changes.as_mut().filter(|v| v.thread == thread && v.turn == turn);
        if let Some(index) = file {
            let view = open?;
            let ChangeRead::Ready(files) = &view.files else {
                return None;
            };
            if files.get(index as usize)?.detail != ChangeDetail::Text {
                return None;
            }
            view.previous = Previous::Idle;
            if view.diff.as_ref().is_some_and(|(shown, _)| *shown == index) {
                view.diff = None;
                return None;
            }
            view.diff = Some((index, ChangeRead::Loading));
        } else if open.is_some() {
            self.changes = None;
            return None;
        } else {
            self.changes = Some(OpenChanges {
                summary,
                thread: thread.clone(),
                turn,
                previous: Previous::Idle,
                files: if summary.files > 0 {
                    ChangeRead::Loading
                } else if summary.incomplete {
                    ChangeRead::Unavailable
                } else {
                    ChangeRead::Ready(Arc::default())
                },
                diff: None,
            });
            if summary.files == 0 {
                return None;
            }
        }
        Some(AgentCommand::ReadChanges { thread, turn, file })
    }

    pub(super) fn toggle_act(&mut self, id: String) {
        if !self.expanded_acts.remove(&id) {
            self.expanded_acts.insert(id);
        }
    }

    pub(super) fn toggle_whole_act(&mut self, id: String) {
        if !self.whole_acts.remove(&id) {
            self.whole_acts.insert(id);
        }
    }

    pub(super) fn toggle_context(&mut self, turn: u64) {
        if !self.expanded_context.remove(&turn) {
            self.expanded_context.insert(turn);
        }
    }

    pub(super) fn toggle_acts(&mut self, turn: u64) {
        if !self.opened_turns.remove(&turn) {
            self.opened_turns.insert(turn);
        }
    }

    pub(super) fn toggle_subagent(&mut self, id: String) {
        if !self.expanded_subagents.remove(&id) {
            self.expanded_subagents.insert(id);
        }
    }

    pub(super) fn toggle_subagent_group(&mut self, turn: u64) {
        if !self.folded_subagent_groups.remove(&turn) {
            self.folded_subagent_groups.insert(turn);
        }
    }
}
