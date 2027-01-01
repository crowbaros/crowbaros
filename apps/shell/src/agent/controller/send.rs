// SPDX-License-Identifier: MIT
use super::super::state::{ModePick, SettingPick};
use super::super::types::AgentCommand;
use super::*;
use crate::agent::slash::{self, Menu, Resolve, Run, Take};
use crowbar_protocol::lever::CopyStart;
use std::ops::Range;

enum CommandSource {
    Picker,
    Standalone,
    Inline(Range<usize>),
}

impl CommandSource {
    fn selection(menu: &Menu) -> Self {
        menu.inline.clone().map_or(Self::Standalone, Self::Inline)
    }

    fn finish(&self, controller: &mut AgentController, effects: &mut Vec<AgentEffect>) {
        match self {
            Self::Picker => {}
            Self::Standalone => controller.set_composer_text("", effects),
            Self::Inline(range) => {
                controller.replace_command(range.clone(), "", effects);
            }
        }
    }
}

impl AgentController {
    pub(super) fn acknowledge_message(&mut self, from: Option<&str>, thread: &str, open: bool) -> Option<String> {
        if let Some(submission) = self.composer.submission_from(from)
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
        if from.is_none()
            && self.state.thread() == Some(thread)
            && let Some(id) = self
                .composer
                .pending_owner()
                .and_then(|owner| self.composer.conversation_project(owner))
        {
            self.in_hand.conversation = Some((thread.to_owned(), id.to_owned()));
        }
        self.composer.acknowledge(from, Some(thread), open)
    }

    pub(super) fn take(&mut self, menu: &Menu, effects: &mut Vec<AgentEffect>) {
        let Some(item) = menu.items.get(self.slash_menu.highlight) else {
            return;
        };
        match item.take.clone() {
            Take::Fill(text) => {
                self.state.clear_error();
                if let Some(range) = menu.inline.clone() {
                    let suffix = &self.composer.current_draft[range.end..];
                    let choice = slash::is_drawer_command(&text)
                        && (range.start != 0
                            || !matches!(
                                slash::resolve(&format!("{}{suffix}", text.trim_end()), &self.state),
                                Resolve::Run(_)
                            ));
                    let insert = if choice || range.end == self.composer.current_draft.len() {
                        &text
                    } else {
                        text.trim_end()
                    };
                    let start = range.start;
                    if !self.replace_command(range, insert, effects) {
                        return;
                    }
                    if choice {
                        self.slash_menu
                            .start_choice(&self.composer.current_draft, start..start + insert.len(), &text);
                    } else if text != "$" {
                        self.slash_menu.dismiss_for(self.composer.current_draft.clone());
                    }
                } else if !self.complete_text(text, effects) {
                    return;
                }
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Take::Run(run) => self.run(run, CommandSource::selection(menu), effects),
            Take::Refuse(why) => self.refuse(why, effects),
            Take::Unavailable => {}
        }
    }

    pub(super) fn pick(&mut self, run: Run, effects: &mut Vec<AgentEffect>) {
        let source = if matches!(run, Run::Settings | Run::SetFreeModels { .. })
            && let Some(menu) = self.menu().filter(|menu| menu.kind == slash::MenuKind::Models)
        {
            CommandSource::selection(&menu)
        } else {
            CommandSource::Picker
        };
        self.run(run, source, effects);
    }

    fn run(&mut self, run: Run, source: CommandSource, effects: &mut Vec<AgentEffect>) {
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
                source.finish(self, effects);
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
                if matches!(source, CommandSource::Standalone) {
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
                source.finish(self, effects);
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
                if matches!(source, CommandSource::Standalone) {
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
                source.finish(self, effects);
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
            Run::PickSwitch { id, on } => {
                let pick = self.state.pick_switch(&id, on);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                self.state.clear_error();
                if self.state.configured()
                    && let SettingPick::SetThread { thread, value, .. } = pick
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetSwitch {
                        thread,
                        switch: value,
                        on,
                    }));
                }
                self.composer.refresh_active_unsent_meta(&self.state);
            }
            Run::RememberMode(mode) => {
                let Some(instance) = self.state.remembered_choice(&mode) else {
                    return self.refuse("Choose a mode offered by this harness.".into(), effects);
                };
                let remember = AgentCommand::RememberMode {
                    instance: instance.to_owned(),
                    cwd: self.state.cwd().map(str::to_owned),
                    model: self.state.shown_model(),
                    mode: mode.clone(),
                };
                self.run(Run::PickMode(mode), source, effects);
                effects.push(AgentEffect::SendLeverCommand(remember));
                return;
            }
            Run::PickMode(mode) => {
                let pick = self.state.pick_mode(&mode);
                if pick == ModePick::Refused {
                    let why = if let Some(parent) = self.state.task_parent().filter(|p| p.access.limited()) {
                        parent.access.description()
                    } else if self.state.mode_locked() {
                        "The Agent is working on this thread. /stop ends the turn."
                    } else {
                        "Choose a mode offered by this harness."
                    };
                    return self.refuse(why.into(), effects);
                }
                source.finish(self, effects);
                self.state.clear_error();
                if self.state.configured()
                    && let ModePick::SetThread { thread, mode } = pick
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetMode { thread, mode }));
                }
                self.composer.refresh_active_unsent_meta(&self.state);
            }
            Run::PickDefaultMode(mode) => {
                source.finish(self, effects);
                self.state.clear_error();
                if self.state.configured() {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetDefaultMode { mode }));
                }
            }
            Run::SetFreeModels { instance, enabled } => {
                if !self.state.connected() || self.state.free_models_instance(&instance).is_none() {
                    return self.refuse("Free hosted Models are unavailable for this harness.".into(), effects);
                }
                source.finish(self, effects);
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
                source.finish(self, effects);
                if self.apply_action(ThreadAction::SignIn(None), effects) {
                    return;
                }
            }
            Run::Settings => {
                self.fetches.picker_put_away();
                source.finish(self, effects);
                if self.apply_action(ThreadAction::OpenSettings { page: None }, effects) {
                    return;
                }
            }
            Run::Side(text) => {
                let question = if matches!(source, CommandSource::Inline(_)) {
                    source.finish(self, effects);
                    None
                } else {
                    Some(text)
                };
                self.open_side(question, None, effects);
                return;
            }
            Run::Launch(message) => {
                if let Some(why) = self.in_hand.launch.blocker() {
                    return self.refuse(why.into(), effects);
                }
                let inline = match source {
                    CommandSource::Inline(range) => Some(range),
                    _ => None,
                };
                self.choose_launch_destination(message, inline, effects);
                return;
            }
            Run::New => {
                source.finish(self, effects);
                self.state.clear_error();
                if self.apply_action(self.new_thread_action(), effects) {
                    return;
                }
            }
            Run::Threads => {
                source.finish(self, effects);
                self.state.clear_error();
                if self.apply_action(ThreadAction::List, effects) {
                    return;
                }
            }
            Run::MakeProject => {
                source.finish(self, effects);
                self.state.clear_error();
                if self.apply_action(ThreadAction::AskMakeProject, effects) {
                    return;
                }
            }
            Run::Secret => {
                source.finish(self, effects);
                self.state.clear_error();
                self.reconcile_ui(effects);
                effects.extend([AgentEffect::OpenSecretForm, AgentEffect::NotifyDrawer]);
                return;
            }
            Run::Stop => {
                if let Some(why) = self.slash_menu.stale_stop(self.current_draft(), &self.state) {
                    return self.refuse(why.into(), effects);
                }
                source.finish(self, effects);
                self.state.clear_error();
                self.stop_turn(effects);
            }
            Run::Archive => {
                source.finish(self, effects);
                self.state.clear_error();
                if self.apply_action(ThreadAction::Archive, effects) {
                    return;
                }
            }
            Run::Delete => {
                source.finish(self, effects);
                self.state.clear_error();
                if self.apply_action(ThreadAction::AskDelete, effects) {
                    return;
                }
            }
            Run::ManageTeam(query) => {
                source.finish(self, effects);
                self.slash_menu.input_changed();
                let current = self
                    .composer
                    .current_delegate(&self.state)
                    .and_then(|delegate| delegate.saved);
                self.slash_menu.team_step(
                    slash::TeamStep::Manage { query, current },
                    &self.composer.current_draft,
                    &self.state,
                );
                self.state.clear_error();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            Run::TeamStep(step) => {
                self.slash_menu
                    .team_step(*step, &self.composer.current_draft, &self.state);
                self.state.clear_error();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            Run::TeamBack => {
                self.slash_menu.team_back();
                self.state.clear_error();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            Run::RemoveTeam => {
                self.slash_menu.input_changed();
                self.composer.remove_staged_delegate(&self.state);
                self.state.clear_error();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            Run::TeamSettings => {
                self.slash_menu.input_changed();
                self.reconcile_ui(effects);
                if self.apply_action(
                    ThreadAction::OpenSettings {
                        page: Some("threads".into()),
                    },
                    effects,
                ) {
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
            Run::PickDelegate { prefix, delegate } => {
                self.slash_menu.input_changed();
                self.state.clear_error();
                self.composer.set_delegate(&self.state, delegate);
                self.set_composer_text(prefix, effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn enter(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.inserting_text()
            || self.state.needs_first_run_card()
            || self.state.list_view()
            || self.in_hand.confirm_delete()
            || self.confirm_promotion()
            || self.project_form_open()
        {
            return;
        }
        if let Some(pq) = &self.asks.pending_question {
            let req_id = pq.link.request.clone();
            self.question_advance(req_id, effects);
            return;
        }
        if self.asks.question_prompt(&self.state).is_some() {
            effects.push(AgentEffect::Focus(FocusTarget::Request));
            return;
        }
        if let Some(menu) = self.menu()
            && !menu.enter_sends
            && (menu.inline.is_some() || !menu.items.is_empty() || menu.empty_completion(&self.composer.current_draft))
        {
            let resolve_exact_model = menu.inline.is_none()
                && menu.kind == slash::MenuKind::Models
                && !self.slash_menu.navigated
                && slash::has_exact_model_match(self.composer.current_draft.trim_end(), &self.state);
            if !resolve_exact_model {
                return self.take(&menu, effects);
            }
        }
        let resolved = slash::resolve(self.composer.current_draft.trim_end(), &self.state);
        match resolved {
            Resolve::Send => self.send(effects),
            Resolve::Run(run) => self.run(run, CommandSource::Standalone, effects),
            Resolve::Fill(text) => {
                if !self.complete_text(text, effects) {
                    return;
                }
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Resolve::Refuse(why) => self.refuse(why, effects),
        }
    }

    pub(super) fn checking_start(&self) -> bool {
        self.fetches.checking_start()
    }

    pub(super) fn checking_commands(&self) -> bool {
        self.fetches.checking_commands()
    }

    pub(super) fn send(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.composer.intake_progress(&self.state).is_some() {
            return;
        }
        if self.state.stopping(self.stopping_threads()) || self.asks.question_prompt(&self.state).is_some() {
            return;
        }
        if self.composer.folder_picker(&self.state).is_some() {
            self.refuse("Finish choosing the working folder before sending.".into(), effects);
            return;
        }
        let target = self.composer.current_goal(&self.state).cloned();
        if self.composer.pending_key().is_some()
            && (self.state.thread().is_none()
                || target.is_some()
                || self.composer.pending_thread() == self.state.thread())
        {
            self.composer.retry_receipt(&mut self.state, None, effects);
            return;
        }
        if let Some(goal) = &target
            && (goal_conversation(&self.state, self.project())
                .is_none_or(|(project, thread)| project != goal.project || self.state.thread() != Some(thread))
                || self.state.takes_text_only())
        {
            return self.refuse(
                "This goal belongs to another project conversation. Check the project or remove the target.".into(),
                effects,
            );
        }
        let query = self.composer.current_draft.clone();
        let trimmed = query.trim();
        let is_slash_command = slash::is_command(&query, &self.state);
        let command_candidate = is_slash_command || crowbar_protocol::lever::has_command_candidate(&query);
        if command_candidate
            && !is_slash_command
            && !self.state.commands_reported()
            && (self.composer.has_current_quotes(&self.state)
                || self.composer.has_current_attachments(&self.state)
                || self.composer.current_delegate(&self.state).is_some()
                || self.state.copy_removed())
            && self.fetches.ask_for_commands(&self.state, Some(&query), effects)
        {
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        if self.state.copy_removed() && !is_slash_command {
            return self.refuse(crowbar_protocol::lever::COPY_REMOVED.into(), effects);
        }
        let staged_secrets = if is_slash_command {
            Vec::new()
        } else {
            self.staged_secrets()
        };
        let (staged_quotes, staged_images, staged_documents, staged_delegate) = if is_slash_command {
            (Vec::new(), Vec::new(), Vec::new(), None)
        } else {
            (
                self.composer.current_quotes(&self.state),
                self.composer.current_images(&self.state),
                self.composer.current_documents(&self.state),
                self.composer.current_delegate(&self.state),
            )
        };
        if trimmed.is_empty()
            && staged_quotes.is_empty()
            && staged_images.is_empty()
            && staged_documents.is_empty()
            && staged_secrets.is_empty()
            && staged_delegate.is_none()
        {
            return;
        }
        if staged_secrets.len() > crowbar_protocol::lever::MAX_SECRET_FIELDS {
            return self.refuse("Remove secrets until eight or fewer remain.".into(), effects);
        }
        let Some(secrets) = self.composer.secrets.for_send(&staged_secrets) else {
            return self.refuse("Add the missing secret again or remove it.".into(), effects);
        };
        if staged_delegate.is_some() && trimmed.is_empty() && staged_quotes.is_empty() {
            return self.refuse("Write a message for the requested delegate.".into(), effects);
        }
        if self.state.needs_first_run_card() {
            return;
        }
        let recheck = self.state.thread().and_then(|id| {
            self.composer
                .rechecks
                .get(id)
                .map(|draft| (id.to_owned(), draft.task.clone()))
        });
        if let Some((_, task)) = &recheck
            && let Some(reason) = self.in_hand.child.recheck(&self.state, task).blocker()
        {
            return self.refuse(reason.into(), effects);
        }
        if self.state.beside_a_parent() && staged_delegate.is_some() {
            return self.refuse(
                "Side can’t delegate a task. Ask for it in the parent thread.".into(),
                effects,
            );
        }
        let has_quotes = !staged_quotes.is_empty();
        let text = if command_candidate && !has_quotes {
            query.clone()
        } else {
            compose_message_with_quotes(&staged_quotes, trimmed)
        };
        if self.state.takes_text_only() {
            if !staged_images.is_empty()
                || !staged_documents.is_empty()
                || !staged_secrets.is_empty()
                || staged_quotes.iter().any(|q| !q.images.is_empty())
            {
                return self.refuse(
                    "Send this Side text and text quotes only. You can attach files once it has replied.".into(),
                    effects,
                );
            }
            if !self.state.can_send() || !self.state.configured() {
                return;
            }
            if is_slash_command && self.state.side_draft().is_some() {
                self.composer.save_unsent_text(&self.state, &query);
            }
            let owner = self.composer.active_key(&self.state);
            let key = self.composer.next_key(&owner);
            let command = if let Some(source) = self.state.side_draft().cloned() {
                let Some(draft_key) = key.clone() else {
                    return self.refuse(
                        "Side could not save this question. Check local storage and try again.".into(),
                        effects,
                    );
                };
                self.state.begin_sending(&text, Some(draft_key.clone()));
                AgentCommand::AskSide(Box::new(crowbar_protocol::lever::AskSide {
                    source,
                    draft_key,
                    text,
                    has_quotes,
                }))
            } else {
                AgentCommand::Send {
                    secrets: Default::default(),
                    goal: None,
                    conversation: None,
                    expected_mode: None,
                    request: Some(self.state.begin_sending(&text, None)),
                    draft_key: None,
                    project: None,
                    workspace: None,
                    thread: self.state.thread().map(str::to_owned),
                    instance: None,
                    text,
                    has_quotes,
                    mode: None,
                    model: None,
                    effort: None,
                    switches: Default::default(),
                    shares: Vec::new(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    delegate: None,
                }
            };
            self.shares.close_share_menu();
            self.composer.forget_removed_quotes();
            self.composer.notices = Default::default();
            let effect = self.dispatch(command, Vec::new(), false);
            self.composer.submit(
                Submission {
                    key,
                    owner,
                    text: query,
                    quotes: staged_quotes.iter().map(|q| q.id).collect(),
                    images: Vec::new(),
                    documents: Vec::new(),
                    secrets: Vec::new(),
                    delegate: None,
                    goal: None,
                },
                effect,
                effects,
            );
            self.reconcile_ui(effects);
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            return;
        }
        if let Some(problem) = self.project().draft_blocker(&self.state) {
            if self.project().received_projects {
                self.refuse(problem.into(), effects);
            }
            return;
        }
        if self.state.awaiting_instance_access()
            && self.state.configured()
            && self.state.can_send()
            && !self.state.no_models_available()
        {
            self.fetches
                .ask_for_thread_instances(&self.state, self.composer.in_conversation_draft(), effects);
            return self.refuse(
                "Checking access for this harness. Review it and send again.".into(),
                effects,
            );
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
        if let Some(place) = self.composer.work_place(&self.state) {
            if let Some(problem) = place.workspace.blocker() {
                self.refuse(format!("{problem}."), effects);
                return;
            }
            if place.asks_for_copy() {
                self.folder_action(super::FolderAction::Create(CopyStart::Current), effects);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return;
            }
        }
        if !self.state.can_send() || !self.state.configured() {
            return;
        }
        if (self.state.destination_chosen() || self.state.own_access_unread())
            && self.fetches.check_start(&mut self.state, effects)
        {
            self.state.clear_error();
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            return;
        }
        if self.state.needs_access_choice(self.composer.in_conversation_draft()) {
            self.refuse(
                self.state
                    .access_problem()
                    .unwrap_or("Choose access from the available modes before sending.")
                    .into(),
                effects,
            );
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
        if recheck.is_some()
            && (!staged_secrets.is_empty()
                || staged_image_count > 0
                || !staged_documents.is_empty()
                || staged_delegate.is_some())
        {
            self.refuse("Send text only for a recheck.".into(), effects);
            return;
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
        if let Some(tid) = thread.as_deref()
            && self.state.working()
            && (!self.state.steering() || self.state.has_pending_follow_up())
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
        let key = self.composer.active_key(&self.state);
        if !secrets.is_empty()
            && std::iter::once(text.as_str())
                .chain(self.composer.attachment_text(&key))
                .any(|part| secrets.values().any(|value| part.contains(value.as_str())))
        {
            return self.refuse("Keep the secret out of the message and file names.".into(), effects);
        }
        let conversation = match &thread {
            None => self.composer.conversation_project(&key).map(str::to_owned),
            Some(id) => {
                let staged = self.staged_conversation(id);
                if staged.is_some_and(|project| !self.matches_conversation(project, id)) {
                    return self.refuse(
                        "A staged selection belongs to a different project conversation. Remove it and choose the project again.".into(),
                        effects,
                    );
                }
                self.in_hand
                    .conversation_for(id)
                    .or_else(|| staged.map(str::to_owned))
                    .or_else(|| target.as_ref().map(|goal| goal.project.clone()))
            }
        };
        if target
            .as_ref()
            .is_some_and(|goal| Some(&goal.project) != conversation.as_ref() || recheck.is_some())
        {
            return self.refuse(
                "Check the goal and the project conversation before sending.".into(),
                effects,
            );
        }
        let draft_key = if target.is_some() {
            self.composer.operation_key()
        } else {
            self.composer.next_key(&key)
        };
        if conversation.is_some() && (thread.is_none() || target.is_some()) && draft_key.is_none() {
            return self.refuse(
                "The project draft could not be saved. Check local storage and try again.".into(),
                effects,
            );
        }
        let expected_mode = conversation.as_ref().and_then(|_| self.state.shown_mode());
        if target.is_some() && expected_mode.is_none() {
            return self.refuse(
                "Check the conversation’s access before sending this goal message.".into(),
                effects,
            );
        }
        let workspace = if conversation.is_some() && thread.is_some() {
            let Some(place) = self.conversation_workspace(effects) else {
                return;
            };
            Some(place)
        } else {
            self.composer
                .workspace(&self.state)
                .and_then(DraftWorkspace::for_send)
                .map(Box::new)
        };
        let request = Some(self.state.begin_sending(&text, draft_key.clone()));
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
        let switches = thread.is_none().then(|| self.state.switches_to_send());
        let images = collect_send_images(&staged_quotes, &staged_images);
        let documents = collect_send_documents(&staged_documents);
        self.shares.close_share_menu();

        let (shares, grants_before_send, route_via_share_worker) =
            self.shares.take_for_send(&self.state, &self.desktop, thread.as_deref());

        let send_delegate = staged_delegate
            .as_ref()
            .map(crowbar_protocol::lever::TurnDelegate::request);
        let submission = Submission {
            key: draft_key.clone(),
            owner: key,
            text: query,
            quotes: staged_quotes.iter().map(|q| q.id).collect(),
            images: staged_images.iter().map(|img| img.id).collect(),
            documents: staged_documents.iter().map(|doc| doc.id).collect(),
            secrets: staged_secrets.iter().map(|s| s.id).collect(),
            delegate: staged_delegate,
            goal: target.as_ref().map(|goal| goal.work.clone()),
        };
        self.composer.forget_removed_quotes();
        self.composer.notices = Default::default();
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        let instance = if thread.is_none() {
            self.state.active_instance().map(str::to_string)
        } else {
            None
        };
        let cmd = if let Some((thread, task)) = recheck {
            AgentCommand::Recheck {
                thread,
                task,
                text,
                has_quotes,
                request,
            }
        } else {
            AgentCommand::Send {
                secrets,
                goal: target.map(|goal| Box::new(goal.work)),
                conversation,
                expected_mode,
                draft_key,
                request,
                project: self.state.draft_project().cloned().map(|mut project| {
                    project.start = project.start.for_send(self.state.inherited_instance(None));
                    Box::new(project)
                }),
                workspace,
                thread,
                instance,
                text,
                has_quotes,
                mode,
                model,
                effort,
                switches,
                shares,
                images,
                documents,
                delegate: send_delegate.map(Box::new),
            }
        };
        let effect = self.dispatch(cmd, grants_before_send, route_via_share_worker);
        self.composer.submit(submission, effect, effects);
        effects.push(AgentEffect::NotifyDrawer);
    }
}
