// SPDX-License-Identifier: MIT
use super::super::state::{ModePick, SettingPick};
use super::super::types::{AgentCommand, QueuedState};
use super::*;
use crate::agent::slash::{self, Menu, Resolve, Run, Take};

impl AgentController {
    pub(super) fn acknowledge_message(&mut self, thread: &str, open: bool) -> Option<String> {
        if let Some(submission) = &self.composer.submitted
            && let Some(source) = self
                .composer
                .quotes
                .get(&submission.owner)
                .into_iter()
                .flatten()
                .rev()
                .filter(|quote| submission.quotes.contains(&quote.id))
                .filter_map(|quote| quote.source.as_ref())
                .find(|source| source.is_native_document())
        {
            self.desktop.remember_source(thread, source);
        }
        self.composer.acknowledge(thread, open)
    }

    pub(super) fn refuse(&mut self, why: String, effects: &mut Vec<AgentEffect>) {
        self.composer.said_of = Some(self.composer.current_draft.clone());
        self.state.show_error(why);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn take(&mut self, menu: &Menu, effects: &mut Vec<AgentEffect>) {
        let Some(item) = menu
            .items
            .get(self.slash_menu.highlight.min(menu.items.len().saturating_sub(1)))
        else {
            return;
        };
        match item.take.clone() {
            Take::Fill(text) => {
                self.state.clear_error();
                self.set_composer_text(text, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Take::Run(run) => self.run(run, effects),
            Take::Refuse(why) => self.refuse(why, effects),
        }
    }

    pub(super) fn run(&mut self, run: Run, effects: &mut Vec<AgentEffect>) {
        self.run_with(run, true, effects);
    }

    /// Carries out a pick or a command. From the message box (`typed`) it
    /// takes what was typed out of the box, and offers a picked Model's
    /// effort levels next; from the picker it leaves the box as it is.
    pub(super) fn run_with(&mut self, run: Run, typed: bool, effects: &mut Vec<AgentEffect>) {
        match run {
            Run::PickInstanceModel { instance, model } => {
                let pick = self.state.pick_instance_model(&instance, &model);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                let known = self.state.has_efforts_for_instance(Some(&instance), &model);
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                self.slash_menu.provider = None;
                if self.state.configured() {
                    if let SettingPick::SetThread {
                        thread,
                        instance: target,
                        value,
                    } = pick
                    {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetModel {
                            thread,
                            model: value,
                            instance: target,
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: Some(instance.clone()),
                            model: self.state.last_model().map(str::to_string),
                            effort: self.state.last_effort().map(str::to_string),
                        }));
                    }
                    if !known && self.fetches.ask_efforts_once(Some(instance.clone()), model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            scope: self.state.catalog_scope(),
                            instance: Some(instance),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.slash_menu.effort_after = Some(model);
                }
                self.composer.refresh_active_unsent_meta(&self.state);
            }
            Run::PickModel(model) => {
                let pick = self.state.pick_model(&model);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                let known = self.state.has_efforts_for(&model);
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                self.slash_menu.provider = None;
                if self.state.configured() {
                    if let SettingPick::SetThread {
                        thread,
                        instance,
                        value,
                    } = pick
                    {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetModel {
                            thread,
                            model: value,
                            instance,
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: self.state.last_pick_instance().map(str::to_string),
                            model: self.state.last_model().map(str::to_string),
                            effort: self.state.last_effort().map(str::to_string),
                        }));
                    }
                    let active_inst = self.state.active_instance().map(str::to_string);
                    if !known && self.fetches.ask_efforts_once(active_inst.clone(), model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            scope: self.state.catalog_scope(),
                            instance: active_inst,
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.slash_menu.effort_after = Some(model);
                }
                self.composer.refresh_active_unsent_meta(&self.state);
            }
            Run::PickEffort(effort) => {
                let pick = self.state.pick_effort(&effort);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.state.configured() {
                    if let SettingPick::SetThread { thread, value, .. } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetEffort {
                            thread,
                            effort: Some(value),
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: self.state.last_pick_instance().map(str::to_string),
                            model: self.state.last_model().map(str::to_string),
                            effort: self.state.last_effort().map(str::to_string),
                        }));
                    }
                }
                self.composer.refresh_active_unsent_meta(&self.state);
            }
            Run::PickMode(mode) => {
                let pick = self.state.pick_mode(&mode);
                if pick == ModePick::Refused {
                    let why = if self.state.permits_mode(&mode) {
                        "The Agent is working on this thread. /stop ends the turn."
                    } else {
                        "Choose a mode offered by this harness."
                    };
                    return self.refuse(why.into(), effects);
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.state.configured()
                    && let ModePick::SetThread { thread, mode } = pick
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetMode { thread, mode }));
                }
                self.composer.refresh_active_unsent_meta(&self.state);
            }
            Run::PickDefaultMode(mode) => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.state.configured() {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetDefaultMode { mode }));
                }
            }
            Run::SetFreeModels { instance, enabled } => {
                if !self.state.connected() || self.state.free_models_instance(&instance).is_none() {
                    return self.refuse("Free hosted Models are unavailable for this harness.".into(), effects);
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                if self.state.configured() {
                    if self.state.last_pick_instance() == Some(&instance) {
                        self.state.begin_choosing_free_models(enabled);
                    }
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
                        instance,
                        enabled,
                    }));
                }
            }
            Run::SignIn => {
                if typed {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::SignIn, effects) {
                    return;
                }
            }
            Run::Settings => {
                self.fetches.picker_put_away();
                if typed || self.composer.current_draft.starts_with('/') {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::OpenSettings { page: None }, effects) {
                    return;
                }
            }
            Run::Side(text) => {
                self.open_side(Some(text), None, effects);
                return;
            }
            Run::New => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.apply_action(self.new_thread_action(), effects) {
                    return;
                }
            }
            Run::Threads => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.apply_action(ThreadAction::List, effects) {
                    return;
                }
            }
            Run::MakeProject => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.apply_action(ThreadAction::AskMakeProject, effects) {
                    return;
                }
            }
            Run::Stop => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                self.stop_turn(effects);
            }
            Run::Archive => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.apply_action(ThreadAction::Archive, effects) {
                    return;
                }
            }
            Run::Delete => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.clear_error();
                if self.apply_action(ThreadAction::AskDelete, effects) {
                    return;
                }
            }
            Run::ReferenceFiles { prefix } => {
                self.state.clear_error();
                self.set_composer_text(prefix, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::OpenFileReferencePicker);
                effects.push(AgentEffect::NotifyDrawer);
                return;
            }
            Run::PickReviewer { prefix, reviewer } => {
                self.state.clear_error();
                self.composer.set_reviewer(&self.state, reviewer);
                self.set_composer_text(prefix, effects);
            }
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn enter(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.state.needs_first_run_card()
            || self.state.list_view()
            || self.in_hand.confirm_delete()
            || self.confirm_promotion()
            || self.project_form_open()
        {
            return;
        }
        if let Some(pq) = &self.asks.pending_question {
            let req_id = pq.request_id.clone();
            self.question_advance(req_id, effects);
            return;
        }
        if let Some(menu) = self.menu()
            && !menu.items.is_empty()
        {
            let resolve_exact_model = menu.kind == slash::MenuKind::Models
                && !self.slash_menu.navigated
                && slash::has_exact_model_match(self.composer.current_draft.trim_end(), &self.state);
            if !resolve_exact_model {
                return self.take(&menu, effects);
            }
        }
        let resolved = slash::resolve(self.composer.current_draft.trim_end(), &self.state);
        match resolved {
            Resolve::Send => self.send(effects),
            Resolve::Run(run) => self.run(run, effects),
            Resolve::Fill(text) => {
                self.set_composer_text(text, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Resolve::Refuse(why) => self.refuse(why, effects),
        }
    }

    pub(super) fn request_receipt(&mut self, effects: &mut Vec<AgentEffect>) {
        if let Some(key) = self.composer.pending_key()
            && self.composer.waiting_for_save.is_none()
            && !self.composer.checking_receipt
            && self.state.connected()
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ResolveDraft {
                key: key.to_owned(),
            }));
            self.composer.checking_receipt = true;
        }
    }

    pub(super) fn checking_start(&self) -> bool {
        self.fetches.checking_start()
    }

    pub(super) fn send(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.in_hand.forks.folders_for(&self.state).is_some() {
            self.refuse("Finish choosing the working folder before sending.".into(), effects);
            return;
        }
        if self.composer.pending_key().is_some() {
            if self.state.connected() && !self.state.sending() && !self.composer.checking_receipt {
                self.state.clear_error();
                self.request_receipt(effects);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            }
            return;
        }
        let query = self.composer.current_draft.clone();
        let trimmed = query.trim();
        let is_slash_command = !matches!(slash::typed(trimmed), slash::Typed::Words);
        let (staged_quotes, staged_images, staged_documents, staged_reviewer) = if is_slash_command {
            (Vec::new(), Vec::new(), Vec::new(), None)
        } else {
            (
                self.composer.current_quotes(&self.state),
                self.composer.current_images(&self.state),
                self.composer.current_documents(&self.state),
                self.composer.current_reviewer(&self.state),
            )
        };
        if trimmed.is_empty()
            && staged_quotes.is_empty()
            && staged_images.is_empty()
            && staged_documents.is_empty()
            && staged_reviewer.is_none()
        {
            return;
        }
        if staged_reviewer.is_some() && trimmed.is_empty() && staged_quotes.is_empty() {
            return self.refuse("Write a message for the requested reviewer.".into(), effects);
        }
        if self.state.needs_first_run_card() {
            return;
        }
        if self.state.in_side() {
            if staged_reviewer.is_some() {
                return self.refuse("Side cannot delegate a reviewer task.".into(), effects);
            }
            if !staged_images.is_empty()
                || !staged_documents.is_empty()
                || staged_quotes.iter().any(|q| !q.images.is_empty())
            {
                return self.refuse("Send text and text quotes only to Side.".into(), effects);
            }
            if !self.state.can_send() || !self.state.configured() {
                return;
            }
            if is_slash_command && self.state.side_draft().is_some() {
                self.composer.save_unsent_text(&self.state, &query);
            }
            let owner = self.composer.active_key(&self.state);
            let key = self.composer.next_key(&owner);
            let text = compose_message_with_quotes(&staged_quotes, trimmed);
            let command = if let Some(source) = self.state.side_draft() {
                let Some(draft_key) = key.clone() else {
                    return self.refuse(
                        "Side could not save this question. Check local storage and try again.".into(),
                        effects,
                    );
                };
                AgentCommand::AskSide(Box::new(crowbar_protocol::lever::AskSide {
                    source: source.clone(),
                    draft_key,
                    text,
                }))
            } else {
                AgentCommand::Send {
                    draft_key: None,
                    project: None,
                    thread: self.state.thread().map(str::to_owned),
                    instance: None,
                    text,
                    mode: None,
                    model: None,
                    effort: None,
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    reviewer: None,
                }
            };
            self.state.begin_sending();
            self.shares.close_share_menu();
            self.composer.forget_removed_quotes();
            self.composer.attachment_notice = None;
            self.composer.submit(
                Submission {
                    key,
                    owner,
                    text: query,
                    quotes: staged_quotes.iter().map(|q| q.id).collect(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    reviewer: None,
                },
                AgentEffect::SendLeverCommand(command),
                effects,
            );
            self.reconcile_ui(effects);
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            return;
        }
        if self.state.draft_project().is_some() && (self.project().browse_loading || self.project().saving) {
            self.refuse("Wait for the folder check to finish, then send again.".into(), effects);
            return;
        }
        if let Some(project) = self.state.draft_project()
            && self.project().destination(project).is_none()
        {
            self.refuse(
                "The selected project folder changed. Choose the destination again.".into(),
                effects,
            );
            return;
        }
        if let Some(problem) = self.state.draft_problem() {
            self.refuse(problem, effects);
            return;
        }
        if self.state.no_models_available() {
            self.state.report_no_models_available();
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        if !self.state.can_send() || !self.state.configured() {
            return;
        }
        if self.state.destination_chosen() && self.fetches.check_start(&mut self.state, effects) {
            self.state.clear_error();
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            return;
        }
        if self.state.shown_mode().as_deref() == Some(crowbar_protocol::lever::CHOOSE_ACCESS)
            || self.state.thread().is_none()
                && self.state.configured_access(self.state.active_instance())
                && self.state.shown_mode().is_none()
        {
            self.refuse("Choose access from the available modes before sending.".into(), effects);
            return;
        }
        let staged_image_count: usize =
            staged_quotes.iter().map(|q| q.images.len()).sum::<usize>() + staged_images.len();
        if staged_image_count > crate::agent::types::MAX_SEND_IMAGES {
            self.refuse(
                format!(
                    "At most {} images can be sent in one message; remove an image before sending.",
                    crate::agent::types::MAX_SEND_IMAGES
                ),
                effects,
            );
            return;
        }
        if staged_documents.len() > crate::agent::types::MAX_SEND_DOCUMENTS {
            self.refuse(
                format!(
                    "At most {} documents can be sent in one message; remove a document before sending.",
                    crate::agent::types::MAX_SEND_DOCUMENTS
                ),
                effects,
            );
            return;
        }
        let thread = self.state.thread().map(str::to_string);
        let recheck = thread.as_ref().and_then(|id| {
            self.composer
                .rechecks
                .get(id)
                .map(|draft| (id.clone(), draft.task.clone()))
        });
        if let Some((_, task)) = &recheck {
            if self.state.task_parent().is_none_or(|link| &link.task != task) {
                self.refuse("This assignment is no longer available.".into(), effects);
                return;
            }
            if self.state.working() || self.state.can_stop() {
                self.refuse(
                    "Wait for this reviewer to finish, then send the recheck again.".into(),
                    effects,
                );
                return;
            }
            if staged_image_count > 0 || !staged_documents.is_empty() || staged_reviewer.is_some() {
                self.refuse("Send text only for a recheck.".into(), effects);
                return;
            }
        }
        // Validate staged visual targets before consuming them so workspace switches preserve them for retry.
        let staged_visual_to_attach =
            self.shares
                .staged_visual_to_attach(&self.state, &self.desktop, thread.as_deref());
        if let Some(target) = staged_visual_to_attach.as_ref()
            && let Err(msg) = self.desktop.check_visual_target_capturable(target)
        {
            self.refuse(msg, effects);
            return;
        }
        let staged_use_to_attach = self
            .shares
            .staged_use_to_attach(&self.state, &self.desktop, thread.as_deref());
        if let Some(target) = staged_use_to_attach.as_ref()
            && let Err(msg) = self.desktop.check_visual_target_capturable_for(target, true)
        {
            self.refuse(msg, effects);
            return;
        }
        let has_queued_or_steering = self.state.turns().iter().any(|t| {
            t.queued
                .iter()
                .any(|q| matches!(q.state, QueuedState::Queued | QueuedState::Steering))
        });
        if let Some(tid) = thread.as_deref()
            && self.state.working()
            && (!self.state.steering() || has_queued_or_steering)
            && self.shares.has_pending_once_use(tid)
        {
            self.refuse(
                "Wait for the current turn to finish before sharing use for the next turn, or allow use for this thread."
                    .into(),
                effects,
            );
            return;
        }
        if thread.is_none() && is_slash_command {
            self.composer.save_unsent_text(&self.state, &query);
        }
        self.state.begin_sending();
        let (mode, model, effort) = if self.state.draft_project().is_some() {
            let picks = self.state.draft_picks();
            (picks.mode, picks.model, picks.effort)
        } else if thread.is_none() {
            (
                self.state.pending_mode().map(str::to_string),
                self.state.new_thread_model(),
                self.state.new_thread_effort(),
            )
        } else {
            (None, None, None)
        };
        let text = compose_message_with_quotes(&staged_quotes, trimmed);
        let images = collect_send_images(&staged_quotes, &staged_images);
        let documents = collect_send_documents(&staged_documents);
        let key = self.composer.active_key(&self.state);
        self.shares.close_share_menu();

        let (shares, grants_before_send, route_via_share_worker) =
            self.shares.take_for_send(&self.state, &self.desktop, thread.as_deref());

        let draft_key = self.composer.next_key(&key);
        let send_reviewer = staged_reviewer
            .as_ref()
            .map(|r| crowbar_protocol::lever::SendReviewer::Exact {
                instance: r.instance.clone(),
                model: r.model.clone(),
                effort: r.effort.clone(),
            });
        let submission = Submission {
            key: draft_key.clone(),
            owner: key,
            text: query,
            quotes: staged_quotes.iter().map(|q| q.id).collect(),
            images: staged_images.iter().map(|img| img.id).collect(),
            documents: staged_documents.iter().map(|doc| doc.id).collect(),
            reviewer: staged_reviewer,
        };
        self.composer.forget_removed_quotes();
        self.composer.attachment_notice = None;
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        let instance = if thread.is_none() {
            self.state.active_instance().map(str::to_string)
        } else {
            None
        };
        let cmd = if let Some((thread, task)) = recheck {
            AgentCommand::Recheck { thread, task, text }
        } else {
            AgentCommand::Send {
                draft_key,
                project: self.state.draft_project().cloned().map(|mut project| {
                    project.start = project.start.for_send(self.state.inherited_instance(None));
                    Box::new(project)
                }),
                thread,
                instance,
                text,
                mode,
                model,
                effort,
                shares,
                images,
                documents,
                reviewer: send_reviewer,
            }
        };
        let effect = if self.state.hands_stopped() {
            // Keep `hands_stopped` until Fulcrum confirms `stopped: false` so a failed resume retries on next send.
            self.stop_unconfirmed = false;
            AgentEffect::ResumeAndSend {
                grants: grants_before_send,
                command: cmd,
            }
        } else if route_via_share_worker {
            AgentEffect::SendWithShare {
                grants: grants_before_send,
                command: cmd,
            }
        } else {
            AgentEffect::SendLeverCommand(cmd)
        };
        self.composer.submit(submission, effect, effects);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn stop_turn(&self, effects: &mut Vec<AgentEffect>) {
        if self.state.configured()
            && let Some(thread) = self.state.thread().map(str::to_string)
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Stop {
                thread,
                turn: self.state.turn_to_stop(),
            }));
        }
    }
}
