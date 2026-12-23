// SPDX-License-Identifier: MIT
use super::super::types::AgentCommand;
use super::*;
use crowbar_protocol::lever::{NoteDraft, RequestLink, TAKE_BACK, THREAD_CHOICE};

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

    pub(super) fn answer_secret(
        &mut self,
        request: String,
        values: Option<BTreeMap<String, crowbar_protocol::lever::SecretValue>>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if self.state.configured()
            && self
                .pending_ask()
                .is_some_and(|ask| !ask.collapsed && ask.link.request == request)
            && let Some(thread) = self.state.begin_secret_answer(&request, values.as_ref())
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::AnswerSecret {
                thread,
                request,
                values,
            }));
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
    }

    pub(super) fn answer_thread(&mut self, request: String, chosen: Option<String>, effects: &mut Vec<AgentEffect>) {
        if !self.state.configured()
            || !self
                .pending_ask()
                .is_some_and(|ask| !ask.collapsed && ask.link.request == request)
        {
            return;
        }
        self.answer_fields(
            request,
            chosen.map(|id| BTreeMap::from([(THREAD_CHOICE.to_owned(), id)])),
            effects,
        );
    }

    pub(super) fn answer_note(&mut self, request: String, note: Option<NoteDraft>, effects: &mut Vec<AgentEffect>) {
        if !self.state.configured()
            || !self
                .pending_ask()
                .is_some_and(|ask| !ask.collapsed && ask.link.request == request)
        {
            return;
        }
        if let Some(note) = &note {
            self.state.keep_note_edits(&request, note);
        }
        self.answer_fields(request, note.as_ref().map(NoteDraft::fields), effects);
    }

    fn answer_fields(
        &mut self,
        request: String,
        fields: Option<BTreeMap<String, String>>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let answer = if fields.is_some() { "once" } else { "no" };
        let Some(thread) = self.state.begin_thread_answer(&request, answer) else {
            return;
        };
        effects.push(AgentEffect::SendLeverCommand(match fields {
            Some(responses) => AgentCommand::AnswerQuestion {
                thread,
                request,
                responses,
            },
            None => AgentCommand::Answer {
                thread,
                request,
                answer: answer.into(),
            },
        }));
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn take_back_thread(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        if self.state.configured()
            && let Some(thread) = self.state.begin_thread_answer(&request, TAKE_BACK)
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Answer {
                thread,
                request,
                answer: TAKE_BACK.into(),
            }));
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
        }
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
        if !self.state.stopping(self.stopping_threads())
            && let Some((turn, req, _)) = self.asks.structured_question(&self.state)
        {
            let last = req.questions.len().saturating_sub(1);
            if let Some(pq) = &mut self.asks.pending_question
                && self.state.thread() == Some(pq.link.thread.as_str())
                && pq.link.turn == turn
                && pq.link.request == req.id
            {
                pq.question_index = pq.question_index.min(last);
                self.sync_placeholder(effects);
                return;
            }
            let preserve = recovering || self.asks.pending_question_still_waiting(&self.state);
            let prev = self.asks.take_pending_question(&mut self.composer.drafts, preserve);
            let had_pending = prev.is_some();
            let restored = prev.flatten();
            let key = draft_key(&self.state);
            let link = RequestLink {
                thread: key.clone(),
                turn,
                request: req.id.clone(),
                share: false,
            };
            if !had_pending
                && self
                    .asks
                    .keep_draft_in_front(&link, self.composer.writing_follow_up(&self.state))
            {
                self.sync_placeholder(effects);
                return;
            }
            let to_stash = restored
                .filter(|(k, _)| k == &key)
                .map(|(_, s)| s)
                .or_else(|| {
                    (!had_pending && !self.composer.current_draft.is_empty())
                        .then(|| self.composer.current_draft.clone())
                })
                .or_else(|| self.composer.drafts.get(&key).cloned());
            let saved = self.asks.take_saved_progress(&link).unwrap_or_default();
            let question_index = saved.question_index.min(last);
            let drafts = saved.drafts;
            let initial_custom = req
                .questions
                .get(question_index)
                .and_then(|q| drafts.get(&q.id))
                .map_or_default(|d| d.custom.clone());
            self.asks.pending_question = Some(PendingQuestionState {
                link,
                question_index,
                input_notice: saved.input_notice,
                collapsed: saved.collapsed,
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
        self.restore_follow_up(preserve, effects);
        self.sync_placeholder(effects);
    }

    pub(super) fn show_quoted_draft(&mut self, target: &str, effects: &mut Vec<AgentEffect>) {
        let current = self.state.thread() == Some(target);
        if current && self.pending_question().is_some_and(|q| !q.sending) {
            self.restore_follow_up(true, effects);
        }
        self.asks.pause_answers_for_quote(target);
        if current {
            self.sync_pending_question(effects);
        } else {
            self.sync_placeholder(effects);
        }
    }

    fn restore_follow_up(&mut self, preserve: bool, effects: &mut Vec<AgentEffect>) {
        if let Some(stashed_opt) = self.asks.take_pending_question(&mut self.composer.drafts, preserve)
            && !self.state.list_view()
        {
            let key = draft_key(&self.state);
            let restored = match stashed_opt {
                Some((stash_key, stashed)) if stash_key == key => stashed,
                _ => self.composer.drafts.get(&key).cloned().unwrap_or_default(),
            };
            self.composer.set_composer_text_only(restored, effects);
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
        let Some((turn, req, sending)) = self.asks.structured_question(&self.state) else {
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
        if pq.link.turn != turn || pq.link.request != request {
            return;
        }
        pq.input_notice = None;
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
        if self.confirm_promotion() || self.inserting_text() {
            return;
        }
        let Some((turn, req, sending)) = self.asks.structured_question(&self.state) else {
            return;
        };
        if sending || req.id != request {
            return;
        }
        let questions = &req.questions;
        let (idx, drafts) = match &self.asks.pending_question {
            Some(pq) if pq.link.turn == turn && pq.link.request == request => {
                (pq.question_index.min(questions.len().saturating_sub(1)), &pq.drafts)
            }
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
                pq.input_notice = None;
            }
            self.composer.set_composer_text_only(next_custom, effects);
            let has_quotes = self.composer.has_current_quotes(&self.state);
            self.asks.sync_composer_placeholder(&self.state, has_quotes, effects);
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        let mut responses = BTreeMap::new();
        for q in questions {
            let Some(ans) = Asks::resolved_question_answer(q, drafts.get(&q.id)) else {
                return;
            };
            responses.insert(q.id.clone(), ans);
        }
        self.answer_question(request, responses, effects);
        self.sync_pending_question(effects);
    }

    pub(super) fn question_previous(&mut self, request: String, effects: &mut Vec<AgentEffect>) {
        let Some((turn, req, sending)) = self.asks.structured_question(&self.state) else {
            return;
        };
        if sending || req.id != request {
            return;
        }
        let prev_custom = {
            let Some(pq) = &mut self.asks.pending_question else {
                return;
            };
            if pq.link.turn != turn || pq.link.request != request || pq.question_index == 0 {
                return;
            }
            pq.question_index = pq.question_index.saturating_sub(1);
            pq.input_notice = None;
            req.questions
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
            QueuedAsk::Share { request, sending, .. } => {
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
