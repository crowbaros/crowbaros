// SPDX-License-Identifier: MIT
use super::super::types::AgentCommand;
use super::*;
use crate::agent::slash;

impl AgentController {
    pub(super) fn answer_request(&mut self, request: String, answer: String, effects: &mut Vec<AgentEffect>) {
        if let Some(thread) = self.state.begin_answer(&request, &answer)
            && self.state.configured()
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
            && self.state.configured()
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

    pub(super) fn sync_pending_question(&mut self, effects: &mut Vec<AgentEffect>) {
        let recovering = self.state.recovering_work();
        if !recovering {
            self.asks.forget_what_is_settled(&self.state);
        }
        if let Some((req_id, q_count, q_ids)) = self.asks.structured_question(&self.state).map(|(req, _)| {
            let ids: Vec<String> = req.questions.iter().map(|q| q.id.clone()).collect();
            (req.id.clone(), req.questions.len(), ids)
        }) {
            if self
                .asks
                .pending_question
                .as_ref()
                .is_some_and(|p| self.state.thread() == Some(p.thread.as_str()) && p.request_id == req_id)
            {
                if let Some(pq) = &mut self.asks.pending_question {
                    pq.question_index = pq.question_index.min(q_count.saturating_sub(1));
                }
                let has_quotes = self.composer.has_current_quotes(&self.state);
                self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
                return;
            }
            let preserve = recovering || self.asks.pending_question_still_waiting(&self.state);
            let prev = self.asks.take_pending_question(&mut self.composer.drafts, preserve);
            let had_pending = prev.is_some();
            let restored = prev.flatten();
            let key = draft_key(&self.state);
            let to_stash = restored
                .filter(|(k, _)| k == &key)
                .map(|(_, s)| s)
                .or_else(|| {
                    (!had_pending
                        && !self.composer.current_draft.is_empty()
                        && !slash::is_drawer_command(&self.composer.current_draft))
                    .then(|| self.composer.current_draft.clone())
                })
                .or_else(|| self.composer.drafts.get(&key).cloned());
            let saved = self.asks.take_saved_progress(&key, &req_id);
            let question_index = saved
                .as_ref()
                .map_or(0, |s| s.question_index.min(q_count.saturating_sub(1)));
            let drafts = saved.map_or_default(|s| s.drafts);
            let initial_custom = q_ids
                .get(question_index)
                .and_then(|qid| drafts.get(qid))
                .map_or_default(|d| d.custom.clone());
            self.asks.pending_question = Some(PendingQuestionState {
                thread: key.clone(),
                request_id: req_id,
                question_index,
                collapsed: false,
                drafts,
                stashed_composer_draft: to_stash.map(|s| (key, s)),
            });
            self.slash_menu.forget_dismissal();
            self.composer.set_composer_text_only(initial_custom, effects);
            let has_quotes = self.composer.has_current_quotes(&self.state);
            self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
            return;
        }

        let preserve = recovering || self.asks.pending_question_still_waiting(&self.state);
        if let Some(stashed_opt) = self.asks.take_pending_question(&mut self.composer.drafts, preserve) {
            if !self.state.list_view() {
                let key = draft_key(&self.state);
                let restored = match stashed_opt {
                    Some((stash_key, stashed)) if stash_key == key => stashed,
                    _ => self.composer.drafts.get(&key).cloned().unwrap_or_default(),
                };
                self.composer.set_composer_text_only(restored, effects);
            }
            let has_quotes = self.composer.has_current_quotes(&self.state);
            self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
        } else {
            let has_quotes = self.composer.has_current_quotes(&self.state);
            self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
        }
    }

    pub(super) fn sync_placeholder(&mut self, effects: &mut Vec<AgentEffect>) {
        let has_quotes = self.composer.has_current_quotes(&self.state);
        self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
    }

    pub(super) fn question_toggle_option(
        &mut self,
        request: String,
        question_id: String,
        option_label: String,
        effects: &mut Vec<AgentEffect>,
    ) {
        let Some((req, sending)) = self.asks.structured_question(&self.state) else {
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
        let Some(pq) = &mut self.asks.pending_question else {
            return;
        };
        if pq.request_id != request {
            return;
        }
        let entry = pq.drafts.entry(question_id).or_default();
        entry.custom.clear();
        entry.ignored = Default::default();
        if multi {
            if let Some(pos) = entry.selected.iter().position(|v| v == &option_label) {
                entry.selected.remove(pos);
            } else {
                entry.selected.push(option_label);
            }
        } else {
            entry.selected = vec![option_label];
        }
        self.composer.set_composer_text_only(String::new(), effects);
        let has_quotes = self.composer.has_current_quotes(&self.state);
        self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn question_advance(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        if self.confirm_promotion() {
            return;
        }
        let Some((req_id, questions, sending)) = self
            .asks
            .structured_question(&self.state)
            .map(|(req, sending)| (req.id.clone(), req.questions.clone(), sending))
        else {
            return;
        };
        if sending || req_id != request {
            return;
        }
        let (idx, drafts) = match &self.asks.pending_question {
            Some(pq) if pq.request_id == request => (
                pq.question_index.min(questions.len().saturating_sub(1)),
                pq.drafts.clone(),
            ),
            _ => return,
        };
        let Some(active_q) = questions.get(idx) else {
            return;
        };
        if Asks::resolved_question_answer(active_q, drafts.get(&active_q.id)).is_none() {
            return;
        }
        if idx + 1 < questions.len() {
            let next_idx = idx + 1;
            let next_custom = questions
                .get(next_idx)
                .and_then(|q| drafts.get(&q.id))
                .map_or_default(|d| d.custom.clone());
            if let Some(pq) = &mut self.asks.pending_question {
                pq.question_index = next_idx;
            }
            self.composer.set_composer_text_only(next_custom, effects);
            let has_quotes = self.composer.has_current_quotes(&self.state);
            self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        let mut responses = BTreeMap::new();
        for q in &questions {
            let Some(ans) = Asks::resolved_question_answer(q, drafts.get(&q.id)) else {
                return;
            };
            responses.insert(q.id.clone(), ans);
        }
        self.answer_question(request, responses, effects);
        self.sync_pending_question(effects);
    }

    pub(super) fn question_previous(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        let Some((req_id, questions, sending)) = self
            .asks
            .structured_question(&self.state)
            .map(|(req, sending)| (req.id.clone(), req.questions.clone(), sending))
        else {
            return;
        };
        if sending || req_id != request {
            return;
        }
        let prev_custom = {
            let Some(pq) = &mut self.asks.pending_question else {
                return;
            };
            if pq.request_id != request || pq.question_index == 0 {
                return;
            }
            pq.question_index = pq.question_index.saturating_sub(1);
            questions
                .get(pq.question_index)
                .and_then(|q| pq.drafts.get(&q.id))
                .map_or_default(|d| d.custom.clone())
        };
        self.composer.set_composer_text_only(prev_custom, effects);
        let has_quotes = self.composer.has_current_quotes(&self.state);
        self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn answer_waiting(&mut self, place: usize, effects: &mut Vec<AgentEffect>) {
        if self.in_hand.confirm_delete() || self.project_form_open() {
            return;
        }
        let Some(head) = self.asks.queue(&self.state).into_iter().next() else {
            return;
        };
        match head {
            QueuedAsk::Request { request, sending, .. } => {
                if sending.is_some() || (request.kind == "question" && !request.questions.is_empty()) {
                    return;
                }
                if let Some(choice) = request.answers.get(place) {
                    let req_id = request.id.clone();
                    let answer = choice.answer.clone();
                    self.answer_request(req_id, answer, effects);
                    self.sync_pending_question(effects);
                }
            }
            QueuedAsk::Share { request, sending } => {
                if sending.is_some() {
                    return;
                }
                const SHARE_ANSWERS: [&str; 3] = ["once", "allowance", "no"];
                if let Some(&answer) = SHARE_ANSWERS.get(place) {
                    let req_id = request.id.clone();
                    self.shares
                        .answer_share(&mut self.state, req_id, answer.to_string(), effects);
                    self.sync_pending_question(effects);
                }
            }
        }
    }
}
