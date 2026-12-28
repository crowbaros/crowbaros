// SPDX-License-Identifier: MIT
use crowbar_protocol::lever::RequestLink;
use std::collections::HashMap;

use super::types::{AgentEffect, PendingAskKind, PendingAskSnapshot, PendingQuestionDraft, PendingQuestionSnapshot};
use crate::agent::state::AgentState;
use crate::agent::types::{Request, RequestQuestion, RequestView, ShareRequest, request_view, share_request_view};

const DEFAULT_COMPOSER_PLACEHOLDER: &str = "Ask the Agent. / for commands";
const QUOTES_COMPOSER_PLACEHOLDER: &str = "Add an optional message";

#[derive(Debug)]
pub(super) struct RequestPlace {
    link: RequestLink,
    chosen: bool,
    collapsed: bool,
    question_collapsed: Option<bool>,
}

#[derive(Debug)]
pub(super) struct Asks {
    pub(super) pending_question: Option<PendingQuestionState>,
    pub(super) chosen: Option<RequestLink>,
    saved_question_progress: HashMap<RequestLink, SavedQuestionProgress>,
    collapsed: Option<RequestLink>,
    last_composer_placeholder: String,
}

impl Asks {
    pub(super) fn new() -> Self {
        Self {
            pending_question: None,
            chosen: None,
            saved_question_progress: HashMap::new(),
            collapsed: None,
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
        let link = head.link(state);
        let collapsed = self.collapsed.as_ref() == Some(&link);
        let kind = match head {
            QueuedAsk::Request { request, .. } if request.kind == "question" && !request.questions.is_empty() => {
                if let Some(question) = pq {
                    return Some(PendingAskSnapshot {
                        link,
                        collapsed: question.collapsed,
                        kind: PendingAskKind::Question(question.clone()),
                        pending_count,
                    });
                }
                if !collapsed {
                    return None;
                }
                let index = self
                    .saved_question_progress
                    .get(&link)
                    .map_or(0, |saved| saved.question_index)
                    .min(request.questions.len() - 1);
                PendingAskKind::QuestionPrompt {
                    prompt: request.questions[index].prompt.clone(),
                }
            }
            QueuedAsk::Request {
                request,
                subagent_title,
                sending,
                ..
            } => PendingAskKind::Request {
                request: request.clone(),
                subagent_title: subagent_title.map(str::to_string),
                sending,
            },
            QueuedAsk::Share { request, sending, .. } => PendingAskKind::Share {
                request: request.clone(),
                sending,
            },
        };
        Some(PendingAskSnapshot {
            link,
            kind,
            collapsed,
            pending_count,
        })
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
        let (turn, req, sending) = self.structured_question(state)?;
        if turn != pq.link.turn || req.id != pq.link.request || state.thread() != Some(pq.link.thread.as_str()) {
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
            thread: pq.link.thread.clone(),
            request_id: req.id.clone(),
            question_index: idx,
            question_count: req.questions.len(),
            active_question: active_q,
            selected_options,
            custom_answer,
            input_notice: pq.input_notice.clone(),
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
                prev.link,
                SavedQuestionProgress {
                    question_index: prev.question_index,
                    collapsed: prev.collapsed,
                    input_notice: prev.input_notice,
                    drafts: prev.drafts,
                    resume_answer: true,
                },
            );
        }
        let restored = if let Some((stash_key, stashed)) = prev.stashed_composer_draft {
            if stashed.trim().is_empty() {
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
        if let Some(unusable) = state.fixed_harness_problem() {
            return unusable.fixed_harness_hint().into();
        }
        if let Some(unusable) = state.instance_unusable() {
            return unusable.placeholder(state.has_other_enabled_instance());
        }
        if state.beside_a_parent() && !has_quotes {
            return "Ask in Side".to_owned();
        }
        if state.task_parent().is_some() && !has_quotes {
            return "Message this thread".to_owned();
        }
        if self.question_prompt(state).is_some() {
            "Write a follow-up".into()
        } else if has_quotes {
            QUOTES_COMPOSER_PLACEHOLDER.to_string()
        } else if state.queues_follow_up() {
            "Queue a follow-up".into()
        } else if state.current_turn().is_some() {
            "Write a follow-up".into()
        } else {
            DEFAULT_COMPOSER_PLACEHOLDER.to_string()
        }
    }

    pub(super) fn place(&self, state: &AgentState) -> Option<RequestPlace> {
        let link = self.queue(state).first()?.link(state);
        let chosen = self.chosen.as_ref() == Some(&link);
        let collapsed = self.collapsed.as_ref() == Some(&link);
        let question_collapsed = self
            .pending_question
            .as_ref()
            .filter(|q| q.link == link)
            .map(|q| q.collapsed);
        (chosen || collapsed || question_collapsed.is_some()).then_some(RequestPlace {
            link,
            chosen,
            collapsed,
            question_collapsed,
        })
    }

    pub(super) fn restore_place(
        &mut self,
        place: Option<&RequestPlace>,
        state: &AgentState,
        source: &crate::agent::types::ResumedThread,
    ) {
        let Some(place) = place.filter(|p| waiting_in_record(&p.link, source) && state.request_waits(&p.link)) else {
            return;
        };
        self.chosen = place.chosen.then(|| place.link.clone());
        self.collapsed = place.collapsed.then(|| place.link.clone());
        if let Some(saved) = self.saved_question_progress.get_mut(&place.link) {
            if place.collapsed {
                saved.resume_answer = false;
                saved.collapsed = true;
            } else if let Some(collapsed) = place.question_collapsed {
                saved.resume_answer = true;
                saved.collapsed = collapsed;
            }
        }
    }

    pub(super) fn choose(&mut self, request: Option<RequestLink>) {
        if let Some(link) = &request
            && let Some(saved) = self.saved_question_progress.get_mut(link)
        {
            saved.resume_answer = true;
            saved.collapsed = false;
        }
        self.chosen = request;
    }

    pub(super) fn pause_answers_for_quote(&mut self, thread: &str) {
        for (link, progress) in &mut self.saved_question_progress {
            if link.thread == thread {
                progress.resume_answer = false;
            }
        }
    }

    pub(super) fn keep_draft_in_front(&mut self, link: &RequestLink, writing: bool) -> bool {
        if self
            .saved_question_progress
            .get(link)
            .map_or(self.chosen.as_ref() == Some(link), |progress| progress.resume_answer)
        {
            self.collapsed.take_if(|current| current == link);
            return false;
        }
        if writing {
            self.collapsed = Some(link.clone());
        }
        self.collapsed.as_ref() == Some(link)
    }

    pub(super) fn question_prompt(&self, state: &AgentState) -> Option<&RequestLink> {
        let link = self.collapsed.as_ref()?;
        let (turn, req, sending) = self.structured_question(state)?;
        (!sending && state.thread() == Some(&link.thread) && link.turn == turn && link.request == req.id && !link.share)
            .then_some(link)
    }

    pub(super) fn fold_for_task(&mut self, state: &AgentState) {
        self.collapsed = self.queue(state).first().map(|ask| ask.link(state));
        if let Some(link) = &self.collapsed
            && let Some(saved) = self.saved_question_progress.get_mut(link)
        {
            saved.resume_answer = false;
        }
    }

    pub(super) fn toggle_collapsed(&mut self, state: &AgentState, effects: &mut Vec<AgentEffect>) {
        if let Some(pq) = &mut self.pending_question {
            pq.collapsed = !pq.collapsed;
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        } else if let Some(head) = self.queue(state).into_iter().next() {
            let link = head.link(state);
            self.collapsed = (self.collapsed.as_ref() != Some(&link)).then_some(link);
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(super) fn drawer_reset(&mut self, drafts: &mut HashMap<String, String>) {
        self.take_pending_question(drafts, true);
        self.collapsed = None;
        self.last_composer_placeholder = DEFAULT_COMPOSER_PLACEHOLDER.to_string();
    }

    pub(super) fn put_away(&mut self, drafts: &mut HashMap<String, String>) {
        self.chosen = None;
        self.take_pending_question(drafts, true);
        self.collapsed = None;
    }

    pub(super) fn forget_thread(&mut self, thread: &str) {
        self.saved_question_progress.retain(|link, _| link.thread != thread);
        if self.pending_question.as_ref().is_some_and(|q| q.link.thread == thread) {
            self.pending_question = None;
        }
    }

    pub(super) fn forget_what_is_settled(&mut self, state: &AgentState) {
        self.saved_question_progress.retain(|link, _| {
            state.thread() != Some(link.thread.as_str())
                || !state.turns().iter().any(|turn| {
                    turn.turn == link.turn
                        && turn.requests.iter().any(|r| {
                            r.id == link.request
                                && !matches!(
                                    request_view(&turn.state, r),
                                    RequestView::Waiting | RequestView::Sending(_)
                                )
                        })
                })
        });

        if let Some(link) = &self.collapsed
            && self.queue(state).first().is_none_or(|head| &head.link(state) != link)
        {
            self.collapsed = None;
        }
    }

    pub(super) fn pending_question_still_waiting(&self, state: &AgentState) -> bool {
        let Some(pq) = self.pending_question.as_ref() else {
            return false;
        };
        state.thread() == Some(pq.link.thread.as_str())
            && state.turns().iter().any(|turn| {
                turn.turn == pq.link.turn
                    && turn.requests.iter().any(|r| {
                        r.id == pq.link.request
                            && matches!(
                                request_view(&turn.state, r),
                                RequestView::Waiting | RequestView::Sending(_)
                            )
                    })
            })
    }

    pub(super) fn take_saved_progress(&mut self, link: &RequestLink) -> Option<SavedQuestionProgress> {
        self.saved_question_progress.remove(link)
    }

    pub(super) fn queue<'a>(&self, state: &'a AgentState) -> Vec<QueuedAsk<'a>> {
        if state.list_view() {
            return Vec::new();
        }
        self.thread_queue(state)
    }

    pub(super) fn thread_queue<'a>(&self, state: &'a AgentState) -> Vec<QueuedAsk<'a>> {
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
                    turn: turn.turn,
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
                queue.push(QueuedAsk::Share {
                    turn: turn.turn,
                    request: req,
                    sending,
                });
            }
        }
        if let Some(index) = chosen {
            queue[..=index].rotate_right(1);
        }
        queue
    }

    pub(super) fn structured_question<'a>(&self, state: &'a AgentState) -> Option<(u64, &'a Request, bool)> {
        match self.queue(state).into_iter().next()? {
            QueuedAsk::Request {
                turn, request, sending, ..
            } if request.kind == "question" && !request.questions.is_empty() => {
                Some((turn, request, sending.is_some()))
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
        turn: u64,
        request: &'a Request,
        subagent_title: Option<&'a str>,
        sending: Option<String>,
    },
    Share {
        turn: u64,
        request: &'a ShareRequest,
        sending: Option<String>,
    },
}

impl QueuedAsk<'_> {
    pub(super) fn link(&self, state: &AgentState) -> RequestLink {
        let (turn, request, share) = match self {
            Self::Request { turn, request, .. } => (*turn, &request.id, false),
            Self::Share { turn, request, .. } => (*turn, &request.id, true),
        };
        RequestLink {
            thread: state.thread().unwrap_or_default().to_owned(),
            turn,
            request: request.clone(),
            share,
        }
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct SavedQuestionProgress {
    pub(super) question_index: usize,
    pub(super) collapsed: bool,
    pub(super) input_notice: Option<String>,
    pub(super) drafts: HashMap<String, PendingQuestionDraft>,
    resume_answer: bool,
}

#[derive(Clone, Debug)]
pub(super) struct PendingQuestionState {
    pub(super) link: RequestLink,
    pub(super) question_index: usize,
    pub(super) input_notice: Option<String>,
    pub(super) collapsed: bool,
    pub(super) drafts: HashMap<String, PendingQuestionDraft>,
    pub(super) stashed_composer_draft: Option<(String, String)>,
}
