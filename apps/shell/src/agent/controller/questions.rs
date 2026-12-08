// SPDX-License-Identifier: MIT
use super::super::types::{AgentCommand, Request, RequestQuestion, RequestView, request_view, share_request_view};
use super::*;
use crate::agent::slash;

impl AgentController {
    pub(super) fn answer_request(&mut self, request: String, answer: String, effects: &mut Vec<AgentEffect>) {
        if let Some(thread) = self.state.begin_answer(&request, &answer)
            && self.state.configured
        {
            effects.push(AgentEffect::LogRequestAnswer(answer.clone()));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Answer {
                thread,
                request,
                answer,
            }));
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn answer_question(
        &mut self,
        request: String,
        responses: BTreeMap<String, String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if let Some(thread) = self.state.begin_answer_question(&request, &responses)
            && self.state.configured
        {
            effects.push(AgentEffect::LogRequestAnswer("reply".into()));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::AnswerQuestion {
                thread,
                request,
                responses,
            }));
        }
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn set_composer_text_only(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let text = text.into();
        self.current_draft = text.clone();
        if let Some(prev) = effects
            .iter_mut()
            .rev()
            .find(|e| matches!(e, AgentEffect::SetComposerText(_)))
        {
            *prev = AgentEffect::SetComposerText(text);
        } else {
            effects.push(AgentEffect::SetComposerText(text));
        }
    }

    pub(super) fn sync_composer_placeholder(&mut self, effects: &mut Vec<AgentEffect>) {
        let desired = self.composer_placeholder();
        if desired != self.last_composer_placeholder {
            self.last_composer_placeholder = desired.clone();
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

    pub(super) fn active_ask_queue(&self) -> Vec<QueuedAsk<'_>> {
        if self.state.list_view {
            return Vec::new();
        }
        let mut queue = Vec::new();
        for turn in &self.state.turns {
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
                queue.push(QueuedAsk::Request {
                    request: req,
                    subagent_title,
                    sending,
                });
            }
        }
        for turn in &self.state.turns {
            for req in &turn.share_requests {
                let sending = match share_request_view(&turn.state, req) {
                    RequestView::Waiting => None,
                    RequestView::Sending(name) => Some(name),
                    _ => continue,
                };
                queue.push(QueuedAsk::Share { request: req, sending });
            }
        }
        queue
    }

    pub(super) fn active_structured_question(&self) -> Option<(&Request, bool)> {
        match self.active_ask_queue().into_iter().next()? {
            QueuedAsk::Request { request, sending, .. }
                if request.kind == "question" && !request.questions.is_empty() =>
            {
                Some((request, sending.is_some()))
            }
            _ => None,
        }
    }

    pub(super) fn pending_ask_snapshot(&self, pq: Option<&PendingQuestionSnapshot>) -> Option<PendingAskSnapshot> {
        let queue = self.active_ask_queue();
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

    pub(super) fn pending_question_snapshot(&self) -> Option<PendingQuestionSnapshot> {
        let pq = self.pending_question.as_ref()?;
        let (req, sending) = self.active_structured_question()?;
        if req.id != pq.request_id {
            return None;
        }
        let idx = pq.question_index.min(req.questions.len().saturating_sub(1));
        let active_q = req.questions.get(idx)?.clone();
        let active_draft = pq.drafts.get(&active_q.id);
        let custom_answer = active_draft.map(|d| d.custom.clone()).unwrap_or_default();
        let selected_options = if !custom_answer.trim().is_empty() {
            Vec::new()
        } else {
            active_draft.map(|d| d.selected.clone()).unwrap_or_default()
        };
        let can_advance = Self::resolved_question_answer(&active_q, active_draft).is_some();
        let is_complete = req
            .questions
            .iter()
            .all(|q| Self::resolved_question_answer(q, pq.drafts.get(&q.id)).is_some());
        let dismissible = req.answers.iter().any(|a| a.answer == "no");
        Some(PendingQuestionSnapshot {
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
    /// thread draft back into `self.drafts`.
    ///
    /// Returns `None` if no question was active, `Some(None)` if a question
    /// was active with no prior composer draft, or `Some(Some((key, draft)))`
    /// if a prior draft was stashed.
    pub(super) fn take_pending_question(&mut self, preserve_progress: bool) -> Option<Option<(String, String)>> {
        let prev = self.pending_question.take()?;
        if preserve_progress {
            if self.saved_question_progress.len() >= 16
                && let Some(evict_key) = self.saved_question_progress.keys().next().cloned()
            {
                self.saved_question_progress.remove(&evict_key);
            }
            self.saved_question_progress.insert(
                prev.request_id,
                SavedQuestionProgress {
                    question_index: prev.question_index,
                    drafts: prev.drafts,
                },
            );
        }
        let restored = if let Some((stash_key, stashed)) = prev.stashed_composer_draft {
            if stashed.trim().is_empty() || slash::is_drawer_command(&stashed) {
                self.drafts.remove(&stash_key);
            } else {
                self.drafts.insert(stash_key.clone(), stashed.clone());
            }
            Some((stash_key, stashed))
        } else {
            None
        };
        Some(restored)
    }

    pub(super) fn sync_pending_question(&mut self, effects: &mut Vec<AgentEffect>) {
        self.saved_question_progress.retain(|req_id, _| {
            !self.state.turns.iter().any(|turn| {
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
            .active_ask_queue()
            .into_iter()
            .next()
            .is_some_and(|head| self.collapsed_ask_id.as_deref() == Some(head.id()));
        if !head_matches_collapsed {
            self.collapsed_ask_id = None;
        }
        if let Some((req_id, q_count, q_ids)) = self.active_structured_question().map(|(req, _)| {
            let ids: Vec<String> = req.questions.iter().map(|q| q.id.clone()).collect();
            (req.id.clone(), req.questions.len(), ids)
        }) {
            if self.pending_question.as_ref().is_some_and(|p| p.request_id == req_id) {
                if let Some(pq) = &mut self.pending_question {
                    pq.question_index = pq.question_index.min(q_count.saturating_sub(1));
                }
                self.sync_composer_placeholder(effects);
                return;
            }
            let prev = self.take_pending_question(false);
            let had_pending = prev.is_some();
            let restored = prev.flatten();
            let key = draft_key(&self.state);
            let to_stash = restored
                .filter(|(k, _)| k == &key)
                .map(|(_, s)| s)
                .or_else(|| {
                    (!had_pending && !self.current_draft.is_empty() && !slash::is_drawer_command(&self.current_draft))
                        .then(|| self.current_draft.clone())
                })
                .or_else(|| self.drafts.get(&key).cloned());
            let saved = self.saved_question_progress.remove(&req_id);
            let question_index = saved
                .as_ref()
                .map(|s| s.question_index.min(q_count.saturating_sub(1)))
                .unwrap_or(0);
            let drafts = saved.map(|s| s.drafts).unwrap_or_default();
            let initial_custom = q_ids
                .get(question_index)
                .and_then(|qid| drafts.get(qid))
                .map(|d| d.custom.clone())
                .unwrap_or_default();
            self.pending_question = Some(PendingQuestionState {
                request_id: req_id,
                question_index,
                collapsed: false,
                drafts,
                stashed_composer_draft: to_stash.map(|s| (key, s)),
            });
            self.slash_menu.forget_dismissal();
            self.set_composer_text_only(initial_custom, effects);
            self.sync_composer_placeholder(effects);
            return;
        }

        if let Some(stashed_opt) = self.take_pending_question(false) {
            if !self.state.list_view {
                let key = draft_key(&self.state);
                let restored = match stashed_opt {
                    Some((stash_key, stashed)) if stash_key == key => stashed,
                    _ => self.drafts.get(&key).cloned().unwrap_or_default(),
                };
                self.set_composer_text_only(restored, effects);
            }
            self.sync_composer_placeholder(effects);
        } else {
            self.sync_composer_placeholder(effects);
        }
    }

    pub(super) fn question_toggle_option(
        &mut self,
        request: String,
        question_id: String,
        option_label: String,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some((req, sending)) = self.active_structured_question() else {
            return;
        };
        if sending || req.id != request {
            return;
        }
        let Some(q) = req.questions.iter().find(|q| q.id == question_id) else {
            return;
        };
        let multi = q.multi_select;
        if !q.options.iter().any(|o| o.label == option_label) {
            return;
        }
        let Some(pq) = &mut self.pending_question else {
            return;
        };
        if pq.request_id != request {
            return;
        }
        let entry = pq.drafts.entry(question_id).or_default();
        entry.custom.clear();
        if multi {
            if let Some(pos) = entry.selected.iter().position(|v| v == &option_label) {
                entry.selected.remove(pos);
            } else {
                entry.selected.push(option_label);
            }
        } else {
            entry.selected = vec![option_label];
        }
        self.set_composer_text_only(String::new(), effects);
        self.sync_composer_placeholder(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn question_advance(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        let Some((req_id, questions, sending)) = self
            .active_structured_question()
            .map(|(req, sending)| (req.id.clone(), req.questions.clone(), sending))
        else {
            return;
        };
        if sending || req_id != request {
            return;
        }
        let (idx, drafts) = match &self.pending_question {
            Some(pq) if pq.request_id == request => (
                pq.question_index.min(questions.len().saturating_sub(1)),
                pq.drafts.clone(),
            ),
            _ => return,
        };
        let Some(active_q) = questions.get(idx) else {
            return;
        };
        if Self::resolved_question_answer(active_q, drafts.get(&active_q.id)).is_none() {
            return;
        }
        if idx + 1 < questions.len() {
            let next_idx = idx + 1;
            let next_custom = questions
                .get(next_idx)
                .and_then(|q| drafts.get(&q.id))
                .map(|d| d.custom.clone())
                .unwrap_or_default();
            if let Some(pq) = &mut self.pending_question {
                pq.question_index = next_idx;
            }
            self.set_composer_text_only(next_custom, effects);
            self.sync_composer_placeholder(effects);
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        let mut responses = BTreeMap::new();
        for q in &questions {
            let Some(ans) = Self::resolved_question_answer(q, drafts.get(&q.id)) else {
                return;
            };
            responses.insert(q.id.clone(), ans);
        }
        self.answer_question(request, responses, effects);
        self.sync_pending_question(effects);
    }

    pub(super) fn question_previous(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        let Some((req_id, questions, sending)) = self
            .active_structured_question()
            .map(|(req, sending)| (req.id.clone(), req.questions.clone(), sending))
        else {
            return;
        };
        if sending || req_id != request {
            return;
        }
        let prev_custom = {
            let Some(pq) = &mut self.pending_question else {
                return;
            };
            if pq.request_id != request || pq.question_index == 0 {
                return;
            }
            pq.question_index = pq.question_index.saturating_sub(1);
            questions
                .get(pq.question_index)
                .and_then(|q| pq.drafts.get(&q.id))
                .map(|d| d.custom.clone())
                .unwrap_or_default()
        };
        self.set_composer_text_only(prev_custom, effects);
        self.sync_composer_placeholder(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }
}
