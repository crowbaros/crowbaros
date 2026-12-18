// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::RequestLink;
use std::collections::HashMap;

use super::types::{AgentEffect, PendingAskKind, PendingAskSnapshot, PendingQuestionDraft, PendingQuestionSnapshot};
use crate::agent::slash;
use crate::agent::state::AgentState;
use crate::agent::types::{Request, RequestQuestion, RequestView, ShareRequest, request_view, share_request_view};

const DEFAULT_COMPOSER_PLACEHOLDER: &str = "Ask the Agent. / for commands";
const QUOTES_COMPOSER_PLACEHOLDER: &str = "Add a message, or send what you quoted…";

#[derive(Debug)]
pub(super) struct Asks {
    pub(super) pending_question: Option<PendingQuestionState>,
    pub(super) chosen: Option<RequestLink>,
    saved_question_progress: HashMap<(String, String), SavedQuestionProgress>,
    collapsed_ask_id: Option<String>,
    last_composer_placeholder: String,
}

impl Asks {
    pub(super) fn new() -> Self {
        Self {
            pending_question: None,
            chosen: None,
            saved_question_progress: HashMap::new(),
            collapsed_ask_id: None,
            last_composer_placeholder: DEFAULT_COMPOSER_PLACEHOLDER.to_string(),
        }
    }

    pub(super) fn pending_ask_snapshot(
        &self,
        state: &AgentState,
        pq: Option<&PendingQuestionSnapshot>,
    ) -> Option<PendingAskSnapshot> {
        let queue = self.queue(state);
        let pending_count = queue.len();
        let head = queue.into_iter().next()?;
        match head {
            QueuedAsk::Request {
                request,
                subagent_title,
                sending,
            } => {
                if request.kind == "question" && !request.questions.is_empty() {
                    let q = pq?.clone();
                    return Some(PendingAskSnapshot {
                        id: q.request_id.clone(),
                        collapsed: q.collapsed,
                        kind: PendingAskKind::Question(q),
                        pending_count,
                    });
                }
                let id = request.id.clone();
                let collapsed = self.collapsed_ask_id.as_deref() == Some(id.as_str());
                Some(PendingAskSnapshot {
                    id,
                    kind: PendingAskKind::Request {
                        request: request.clone(),
                        subagent_title: subagent_title.map(str::to_string),
                        sending,
                    },
                    collapsed,
                    pending_count,
                })
            }
            QueuedAsk::Share { request, sending } => {
                let id = request.id.clone();
                let collapsed = self.collapsed_ask_id.as_deref() == Some(id.as_str());
                Some(PendingAskSnapshot {
                    id,
                    kind: PendingAskKind::Share {
                        request: request.clone(),
                        sending,
                    },
                    collapsed,
                    pending_count,
                })
            }
        }
    }

    pub(super) fn resolved_question_answer(
        q: &RequestQuestion,
        draft: Option<&PendingQuestionDraft>,
    ) -> Option<String> {
        let draft = draft?;
        let custom = draft.custom.trim();
        if !custom.is_empty() {
            return Some(custom.to_string());
        }
        if draft.selected.is_empty() {
            return None;
        }
        if q.multi_select {
            Some(draft.selected.join(", "))
        } else {
            draft.selected.first().cloned()
        }
    }

    pub(super) fn pending_question_snapshot(&self, state: &AgentState) -> Option<PendingQuestionSnapshot> {
        let pq = self.pending_question.as_ref()?;
        let (req, sending) = self.structured_question(state)?;
        if req.id != pq.request_id || state.thread() != Some(pq.thread.as_str()) {
            return None;
        }
        let idx = pq.question_index.min(req.questions.len().saturating_sub(1));
        let active_q = req.questions.get(idx)?.clone();
        let active_draft = pq.drafts.get(&active_q.id);
        let custom_answer = active_draft.map_or_default(|d| d.custom.clone());
        let selected_options = if !custom_answer.trim().is_empty() {
            Vec::new()
        } else {
            active_draft.map_or_default(|d| d.selected.clone())
        };
        let can_advance = Self::resolved_question_answer(&active_q, active_draft).is_some();
        let is_complete = req
            .questions
            .iter()
            .all(|q| Self::resolved_question_answer(q, pq.drafts.get(&q.id)).is_some());
        let dismissible = req.answers.iter().any(|a| a.answer == "no");
        Some(PendingQuestionSnapshot {
            thread: pq.thread.clone(),
            request_id: req.id.clone(),
            question_index: idx,
            question_count: req.questions.len(),
            active_question: active_q,
            selected_options,
            custom_answer,
            collapsed: pq.collapsed,
            can_advance,
            is_last_question: idx + 1 >= req.questions.len(),
            is_complete,
            sending,
            dismissible,
        })
    }

    /// Takes active `pending_question`, optionally saving its multi-question
    /// progress for later drawer/thread re-entry, and restores any stashed
    /// thread draft back into `drafts`.
    ///
    /// Returns `None` if no question was active, `Some(None)` if a question
    /// was active with no prior composer draft, or `Some(Some((key, draft)))`
    /// if a prior draft was stashed.
    pub(super) fn take_pending_question(
        &mut self,
        drafts: &mut HashMap<String, String>,
        preserve_progress: bool,
    ) -> Option<Option<(String, String)>> {
        let prev = self.pending_question.take()?;
        if preserve_progress {
            if self.saved_question_progress.len() >= 16
                && let Some(evict_key) = self.saved_question_progress.keys().next().cloned()
            {
                self.saved_question_progress.remove(&evict_key);
            }
            self.saved_question_progress.insert(
                (prev.thread, prev.request_id),
                SavedQuestionProgress {
                    question_index: prev.question_index,
                    drafts: prev.drafts,
                },
            );
        }
        let restored = if let Some((stash_key, stashed)) = prev.stashed_composer_draft {
            if stashed.trim().is_empty() || slash::is_drawer_command(&stashed) {
                drafts.remove(&stash_key);
            } else {
                drafts.insert(stash_key.clone(), stashed.clone());
            }
            Some((stash_key, stashed))
        } else {
            None
        };
        Some(restored)
    }

    pub(super) fn sync_composer_placeholder(
        &mut self,
        state: &AgentState,
        has_quotes: bool,
        effects: &mut Vec<AgentEffect>,
    ) {
        let desired = self.composer_placeholder(state, has_quotes);
        if desired != self.last_composer_placeholder {
            self.last_composer_placeholder.clone_from(&desired);
            if let Some(prev) = effects
                .iter_mut()
                .rev()
                .find(|e| matches!(e, AgentEffect::SetComposerPlaceholder(_)))
            {
                *prev = AgentEffect::SetComposerPlaceholder(desired);
            } else {
                effects.push(AgentEffect::SetComposerPlaceholder(desired));
            }
        }
    }

    pub(super) fn composer_placeholder(&self, state: &AgentState, has_quotes: bool) -> String {
        if let Some(q) = self.pending_question_snapshot(state) {
            return if q.active_question.options.is_empty() {
                "Type your answer".to_string()
            } else {
                "Type your own answer".to_string()
            };
        }
        if let Some(unusable) = state.instance_unusable() {
            return unusable.placeholder(state.has_other_enabled_instance());
        }
        if state.in_side() && !has_quotes {
            return "Ask in Side".to_owned();
        }
        if state.task_parent().is_some_and(|task| task.kind.is_review()) && !has_quotes {
            return "Message this reviewer".to_owned();
        }
        if has_quotes {
            QUOTES_COMPOSER_PLACEHOLDER.to_string()
        } else {
            DEFAULT_COMPOSER_PLACEHOLDER.to_string()
        }
    }

    pub(super) fn toggle_collapsed(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        if let Some(pq) = &mut self.pending_question {
            pq.collapsed = !pq.collapsed;
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        } else if let Some(head_id) = self.queue(state).into_iter().next().map(|a| a.id().to_string()) {
            if self.collapsed_ask_id.as_deref() == Some(head_id.as_str()) {
                self.collapsed_ask_id = None;
            } else {
                self.collapsed_ask_id = Some(head_id);
            }
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(super) fn drawer_reset(&mut self, drafts: &mut HashMap<String, String>) {
        self.take_pending_question(drafts, true);
        self.collapsed_ask_id = None;
        self.last_composer_placeholder = DEFAULT_COMPOSER_PLACEHOLDER.to_string();
    }

    pub(super) fn put_away(&mut self, drafts: &mut HashMap<String, String>) {
        self.chosen = None;
        self.take_pending_question(drafts, true);
        self.collapsed_ask_id = None;
    }

    pub(super) fn forget_thread(&mut self, thread: &str) {
        self.saved_question_progress.retain(|(owner, _), _| owner != thread);
        if self.pending_question.as_ref().is_some_and(|q| q.thread == thread) {
            self.pending_question = None;
        }
    }

    pub(super) fn forget_what_is_settled(&mut self, state: &AgentState) {
        self.saved_question_progress.retain(|(owner, req_id), _| {
            state.thread() != Some(owner.as_str())
                || !state.turns().iter().any(|turn| {
                    turn.requests.iter().any(|r| {
                        &r.id == req_id
                            && !matches!(
                                request_view(&turn.state, r),
                                RequestView::Waiting | RequestView::Sending(_)
                            )
                    })
                })
        });

        let head_matches_collapsed = self
            .queue(state)
            .into_iter()
            .next()
            .is_some_and(|head| self.collapsed_ask_id.as_deref() == Some(head.id()));
        if !head_matches_collapsed {
            self.collapsed_ask_id = None;
        }
    }

    pub(super) fn pending_question_still_waiting(&self, state: &AgentState) -> bool {
        let Some(pq) = self.pending_question.as_ref() else {
            return false;
        };
        state.thread() == Some(pq.thread.as_str())
            && state.turns().iter().any(|turn| {
                turn.requests.iter().any(|r| {
                    r.id == pq.request_id
                        && matches!(
                            request_view(&turn.state, r),
                            RequestView::Waiting | RequestView::Sending(_)
                        )
                })
            })
    }

    pub(super) fn take_saved_progress(&mut self, thread: &str, req_id: &str) -> Option<SavedQuestionProgress> {
        self.saved_question_progress
            .remove(&(thread.to_owned(), req_id.to_owned()))
    }

    pub(super) fn queue<'a>(&self, state: &'a AgentState) -> Vec<QueuedAsk<'a>> {
        if state.list_view() {
            return Vec::new();
        }
        let mut queue = Vec::new();
        let mut chosen = None;
        let matches = |turn, request: &str, share| {
            self.chosen.as_ref().is_some_and(|key| {
                state.thread() == Some(&key.thread) && key.turn == turn && key.request == request && key.share == share
            })
        };
        for turn in state.turns() {
            for req in &turn.requests {
                let sending = match request_view(&turn.state, req) {
                    RequestView::Waiting => None,
                    RequestView::Sending(name) => Some(name),
                    _ => continue,
                };
                let subagent_title = req
                    .subagent
                    .as_deref()
                    .and_then(|sid| turn.subagents.iter().find(|s| s.id == sid).map(|s| s.title.as_str()));
                if matches(turn.turn, &req.id, false) {
                    chosen = Some(queue.len());
                }
                queue.push(QueuedAsk::Request {
                    request: req,
                    subagent_title,
                    sending,
                });
            }
        }
        for turn in state.turns() {
            for req in &turn.share_requests {
                let sending = match share_request_view(&turn.state, req) {
                    RequestView::Waiting => None,
                    RequestView::Sending(name) => Some(name),
                    _ => continue,
                };
                if matches(turn.turn, &req.id, true) {
                    chosen = Some(queue.len());
                }
                queue.push(QueuedAsk::Share { request: req, sending });
            }
        }
        if let Some(index) = chosen {
            queue[..=index].rotate_right(1);
        }
        queue
    }

    pub(super) fn structured_question<'a>(&self, state: &'a AgentState) -> Option<(&'a Request, bool)> {
        match self.queue(state).into_iter().next()? {
            QueuedAsk::Request { request, sending, .. }
                if request.kind == "question" && !request.questions.is_empty() =>
            {
                Some((request, sending.is_some()))
            }
            _ => None,
        }
    }
}

pub(super) fn waiting_in_record(link: &RequestLink, record: &crate::agent::types::ResumedThread) -> bool {
    record.thread == link.thread
        && record.turns.iter().any(|turn| {
            turn.turn == link.turn
                && if link.share {
                    turn.share_requests.iter().any(|r| {
                        r.id == link.request && matches!(share_request_view(&turn.state, r), RequestView::Waiting)
                    })
                } else {
                    turn.requests
                        .iter()
                        .any(|r| r.id == link.request && matches!(request_view(&turn.state, r), RequestView::Waiting))
                }
        })
}

pub(super) enum QueuedAsk<'a> {
    Request {
        request: &'a Request,
        subagent_title: Option<&'a str>,
        sending: Option<String>,
    },
    Share {
        request: &'a ShareRequest,
        sending: Option<String>,
    },
}

impl QueuedAsk<'_> {
    pub(super) fn id(&self) -> &str {
        match self {
            QueuedAsk::Request { request, .. } => &request.id,
            QueuedAsk::Share { request, .. } => &request.id,
        }
    }
}

#[derive(Clone, Debug)]
pub(super) struct SavedQuestionProgress {
    pub(super) question_index: usize,
    pub(super) drafts: HashMap<String, PendingQuestionDraft>,
}

#[derive(Clone, Debug)]
pub(super) struct PendingQuestionState {
    pub(super) thread: String,
    pub(super) request_id: String,
    pub(super) question_index: usize,
    pub(super) collapsed: bool,
    pub(super) drafts: HashMap<String, PendingQuestionDraft>,
    pub(super) stashed_composer_draft: Option<(String, String)>,
}
