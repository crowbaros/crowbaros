// SPDX-License-Identifier: MIT
use super::{AgentState, BriefPlace, PendingRetry, RetryChoice, RetryStage};
use crate::agent::types::{AgentCommand, AgentEvent, TurnState};
use crowbar_protocol::lever::{
    ChangeDetail, ChangeSummary, ChangedFile, PreviewRecoveryPoint, RecoveredFiles, RecoveryPreview,
};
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
pub(crate) enum UndoView {
    Choosing,
    Waiting {
        serial: u64,
        target: PreviewRecoveryPoint,
        applying: bool,
    },
    Preview(Arc<RecoveryPreview>),
    Done(Arc<RecoveredFiles>),
    Failed {
        target: PreviewRecoveryPoint,
        message: String,
    },
}

#[derive(Clone, Debug)]
pub(crate) struct OpenChanges {
    pub(crate) summary: ChangeSummary,
    pub(crate) thread: String,
    pub(crate) turn: u64,
    pub(crate) undo: Option<UndoView>,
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

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct PendingSubagent {
    pub(super) thread: String,
    pub(super) subagent: String,
    pub(super) requested_before: Option<u64>,
}

#[derive(Debug)]
pub(super) struct Unfolded {
    pub(super) expanded_acts: HashSet<String>,
    pub(super) whole_acts: HashSet<String>,
    pub(super) whole_requests: HashSet<String>,
    pub(super) expanded_bursts: HashSet<String>,
    pub(super) collapsed_bursts: HashSet<String>,
    pub(super) expanded_thoughts: HashSet<String>,
    pub(super) open_briefs: HashMap<BriefPlace, bool>,
    pub(super) expanded_context: HashSet<u64>,
    pub(super) opened_turns: HashSet<u64>,
    pub(super) changes: Option<OpenChanges>,
    pub(super) undo_serial: u64,
    pub(super) open_subagent: Option<String>,
    pub(super) pending_subagent: Option<PendingSubagent>,
    pub(super) subagent_drafts: super::subagents::Drafts,
    pub(super) collapsed_live_footers: HashSet<u64>,
    pub(super) collapsed_subagent_footers: HashSet<String>,
    pub(super) side_choices: Option<usize>,
    pub(super) waits_folded: bool,
    pub(super) retry: Option<PendingRetry>,
    /// The thread's header shows its menu of further actions.
    pub(super) header_menu: bool,
}

impl Unfolded {
    pub(super) fn new() -> Self {
        Self {
            expanded_acts: HashSet::new(),
            whole_acts: HashSet::new(),
            whole_requests: HashSet::new(),
            expanded_bursts: HashSet::new(),
            collapsed_bursts: HashSet::new(),
            expanded_thoughts: HashSet::new(),
            open_briefs: HashMap::new(),
            expanded_context: HashSet::new(),
            opened_turns: HashSet::new(),
            changes: None,
            undo_serial: 0,
            open_subagent: None,
            pending_subagent: None,
            subagent_drafts: Default::default(),
            collapsed_live_footers: HashSet::new(),
            collapsed_subagent_footers: HashSet::new(),
            side_choices: None,
            waits_folded: true,
            retry: None,
            header_menu: false,
        }
    }

    pub(super) fn asking_retry(&self, state: &AgentState) -> Option<(u64, &RetryChoice)> {
        let retry = self.retry.as_ref()?;
        (retry.stage == RetryStage::Ask && state.retry_offer(retry.turn)?.ask.is_some())
            .then_some((retry.turn, &retry.choice))
    }

    pub(super) fn confirming_move(&self, state: &AgentState) -> Option<&crowbar_protocol::lever::RetryMove> {
        let retry = self.retry.as_ref()?;
        let RetryChoice::Move(target) = &retry.choice else {
            return None;
        };
        (retry.stage == RetryStage::Confirm && state.retry_offer(retry.turn).is_some()).then_some(target.as_ref())
    }

    pub(super) fn fold_all(&mut self) {
        self.expanded_acts.clear();
        self.whole_acts.clear();
        self.whole_requests.clear();
        self.expanded_bursts.clear();
        self.collapsed_bursts.clear();
        self.expanded_thoughts.clear();
        self.open_briefs.clear();
        self.expanded_context.clear();
        self.opened_turns.clear();
        self.changes = None;
        self.open_subagent = None;
        self.pending_subagent = None;
        self.collapsed_live_footers.clear();
        self.collapsed_subagent_footers.clear();
        self.side_choices = None;
        self.retry = None;
        self.waits_folded = true;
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
        if !state.connected()
            || state.list_view()
            || state.thread() != Some(&thread)
            || self.changes.as_ref().is_some_and(OpenChanges::applying)
        {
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
                undo: None,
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

    pub(super) fn toggle_whole_request(&mut self, id: String) {
        if !self.whole_requests.remove(&id) {
            self.whole_requests.insert(id);
        }
    }

    pub(super) fn toggle_context(&mut self, turn: u64) {
        if !self.expanded_context.remove(&turn) {
            self.expanded_context.insert(turn);
        }
    }

    pub(super) fn toggle_burst(&mut self, key: String, turn_opened: bool) {
        if turn_opened {
            if !self.collapsed_bursts.remove(&key) {
                self.collapsed_bursts.insert(key);
            }
        } else if !self.expanded_bursts.remove(&key) {
            self.expanded_bursts.insert(key);
        }
    }

    pub(super) fn toggle_thought(&mut self, id: String) {
        if !self.expanded_thoughts.remove(&id) {
            self.expanded_thoughts.insert(id);
        }
    }

    pub(super) fn toggle_brief(&mut self, place: BriefPlace) {
        if self.open_briefs.remove(&place).is_none() {
            self.open_briefs.insert(place, false);
        }
    }

    pub(super) fn open_whole_brief(&mut self, place: BriefPlace) {
        self.open_briefs.insert(place, true);
    }

    pub(super) fn toggle_whole_brief(&mut self, place: &BriefPlace) {
        if let Some(whole) = self.open_briefs.get_mut(place) {
            *whole = !*whole;
        }
    }

    pub(super) fn toggle_subagent_footer(&mut self, id: String) {
        if !self.collapsed_subagent_footers.remove(&id) {
            self.collapsed_subagent_footers.insert(id);
        }
    }

    pub(super) fn showing_subagent(&self, state: &AgentState) -> Option<&str> {
        let thread = state.thread()?;
        if state.list_view() || self.changes.as_ref().is_some_and(|changes| changes.thread == thread) {
            return None;
        }
        self.open_subagent
            .as_deref()
            .filter(|id| state.find_subagent(id).is_some())
    }

    pub(super) fn forget_gone_subagents(&mut self, state: &AgentState) {
        let here = |id: &str| state.find_subagent(id).is_some();
        if self.open_subagent.as_deref().is_some_and(|id| !here(id)) {
            self.open_subagent = None;
        }
        self.subagent_drafts.forget_finished(state);
        self.collapsed_subagent_footers.retain(|id| here(id));
        self.open_briefs.retain(|place, _| match place {
            BriefPlace::Turn(_) => true,
            BriefPlace::Prompt { subagent, .. } => here(subagent),
        });
    }

    pub(super) fn toggle_subagent(&mut self, id: String) {
        if self.open_subagent.as_deref() == Some(id.as_str()) {
            self.open_subagent = None;
        } else {
            self.changes = None;
            self.open_subagent = Some(id);
        }
    }

    pub(super) fn close_subagent(&mut self) -> bool {
        self.open_subagent.take().is_some()
    }
}
