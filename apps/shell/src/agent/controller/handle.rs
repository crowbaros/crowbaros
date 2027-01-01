// SPDX-License-Identifier: MIT
mod decisions;
mod goals;

use super::{
    AgentController, AgentEffect, AgentIntent, FocusTarget, Origin, ProjectPanel, QuoteTarget, RootOp, ThreadAction,
    Undo, Visit, draft_key,
};
use crate::agent::types::{
    AgentCommand, AgentEvent, ErrorCode, GoalsEvent, HistoryDelivery, NoteReply, NotesEvent, RequestState, ThreadSource,
};

impl AgentController {
    pub(crate) fn suggestion(&self) -> Option<&str> {
        let hint = self.state.suggestion()?;
        let thread = self.state.thread()?;
        if self.composer.dismissed_suggestions.get(thread) == Some(&hint.turn)
            || !self.current_draft().is_empty()
            || self.has_staged_quotes()
            || self.composer.has_current_attachments(&self.state)
            || self.staged_once_use().is_some()
            || self.state.list_view()
            || self.menu().is_some()
            || self.share_menu_open()
            || self.fetches.picker_open()
            || self.pending_ask().is_some()
            || self.asks.pending_question.is_some()
            || self.confirm_delete()
            || self.project_form_open()
            || self.unfolded.header_menu
        {
            return None;
        }
        Some(&hint.text)
    }

    fn dismiss_suggestion(&mut self) {
        if let (Some(thread), Some(hint)) = (self.state.thread(), self.state.suggestion()) {
            self.composer.dismissed_suggestions.insert(thread.into(), hint.turn);
        }
    }

    fn reset_ephemeral_drawer_ui(&mut self) {
        if let Some(Visit::Goals { returning, .. } | Visit::Search { returning, .. }) = &mut self.in_hand.before_visit {
            *returning = None;
        }
        self.asks.drawer_reset(&mut self.composer.drafts);
        self.composer.replace_draft("");
        self.in_hand.clear_results();
        self.in_hand.cancel_delete();
        self.in_hand.child.promotion = None;
        self.in_hand.child.repeat = None;
        self.project.close();
        self.unfolded.fold_all();
        self.slash_menu.drawer_reset();
        self.composer.said_of = None;
        self.fetches.drawer_reset(&self.state);
        self.shares.close_share_menu();
        self.was_choosing = self.state.needs_first_run_card();
    }

    fn refresh_project_start(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.state.sending() {
            return;
        }
        let Some(current) = self.state.draft_project() else {
            return;
        };
        let Some(project) = self.project.destination(current) else {
            if self.project.archived(&current.id).is_some() {
                self.shares.clear_new_thread_shares();
            }
            if self.fetches.checking_start() {
                self.fetches.cancel_start();
                self.state.forget_folder_catalog();
                self.refuse(super::project::DESTINATION_CHANGED.into(), effects);
            }
            return;
        };
        let start_changed = current.start != project.start;
        if self.state.error() == Some(super::project::DESTINATION_CHANGED) {
            self.state.clear_error();
        }
        if start_changed {
            self.state.choose_destination(Some(project.clone()));
            if self.fetches.cancel_stale_start(&self.state) {
                self.refuse(
                    "The project’s starting choices changed. Check them and send again.".into(),
                    effects,
                );
            }
            if self.drawer_up {
                self.reconcile_ui(effects);
            } else {
                self.fetches.catalog_changed(&self.state);
            }
        }
    }

    fn recover_launch(&mut self, mut recovery: super::launch::Recovery, effects: &mut Vec<AgentEffect>) {
        if let Some(mut draft) = recovery.draft {
            if self.composer_visible()
                && !self.project.is_open()
                && self.asks.pending_question.is_none()
                && self.current_draft().is_empty()
                && recovery.owner == self.current_draft_key()
            {
                self.set_composer_text(draft.text, effects);
            } else {
                draft.id = self.composer.allocate_unsent();
                self.composer.unsent_threads.insert(0, draft);
                recovery.reason.push_str(" Find the draft in Threads.");
            }
        }
        self.refuse(recovery.reason, effects);
    }

    pub(crate) fn guidance(&self, thread: &str) -> Option<&super::GuidanceRead> {
        self.fetches.guidance(thread)
    }

    pub(crate) fn hide_guidance(&mut self, thread: &str) {
        self.fetches.hide_guidance(thread);
    }

    pub(crate) fn refresh_guidance(&mut self) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        if self.state.connected() {
            self.fetches.refresh_guidance(&mut effects);
        }
        effects
    }

    /// Handles an event arriving from Lever's surface socket.
    pub(crate) fn handle_event(&mut self, event: AgentEvent) -> Vec<AgentEffect> {
        if let AgentEvent::SubagentControlled { target, message, error } = event {
            return self.unfolded.subagent_drafts.controlled(&target, message, error);
        }
        if let AgentEvent::History(delivery) = event {
            return self.history_delivery(delivery);
        }
        let event = match event {
            AgentEvent::Guidance(guidance) => {
                return self.fetches.guidance_arrived(*guidance);
            }
            AgentEvent::GuidanceRefused(target) => return self.fetches.guidance_refused(&target),
            AgentEvent::Disconnected => {
                self.fetches.guidance_lost();
                event
            }
            _ => event,
        };
        let mut guidance = Vec::new();
        match &event {
            AgentEvent::Connected { .. } => self.fetches.refresh_guidance(&mut guidance),
            AgentEvent::Threads { threads, .. } => self.fetches.threads_changed(threads, None, &mut guidance),
            AgentEvent::ThreadChanges { threads, removed, .. } => {
                self.fetches.threads_changed(threads, Some(removed), &mut guidance);
            }
            AgentEvent::Resumed(record) => {
                self.state.answered_opening(&record.thread);
            }
            _ => {}
        }
        let selection_changed = matches!(
            event,
            AgentEvent::Threads { .. }
                | AgentEvent::ThreadChanges { .. }
                | AgentEvent::Connected { .. }
                | AgentEvent::Sent { .. }
                | AgentEvent::DraftRetired(_)
                | AgentEvent::DraftResolved { .. }
                | AgentEvent::Resumed(_)
                | AgentEvent::Recovered(_)
        );
        self.clear_ended_secrets(&event);
        let archived_open = match &event {
            AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. } => self
                .state
                .thread()
                .filter(|id| threads.iter().any(|t| t.archived && t.thread == *id))
                .map(str::to_owned),
            _ => None,
        };
        let undo_visible = matches!(
            event,
            AgentEvent::Threads { .. }
                | AgentEvent::ThreadChanges { .. }
                | AgentEvent::ThreadUpdated { .. }
                | AgentEvent::ThreadFinished { .. }
                | AgentEvent::Lifecycle { .. }
                | AgentEvent::ThreadRestored(_)
                | AgentEvent::Projects(..)
        ) && self.in_hand.organization.label(&self.state, &self.project).is_some();
        self.in_hand.organization.observe(&event);
        let inspection = self.project.goals().and_then(|panel| panel.inspection.clone());
        let mut effects = match event {
            AgentEvent::ProjectArchivePreview(reply) => {
                let ProjectPanel::ReviewArchive {
                    project,
                    request,
                    preview,
                } = &mut self.project.panel
                else {
                    return Vec::new();
                };
                if self.project.saving || reply.project != *project || reply.request.as_ref() != Some(request) {
                    return Vec::new();
                }
                request.clear();
                *preview = Some(reply);
                vec![AgentEffect::NotifyDrawer]
            }
            AgentEvent::ProjectArchived {
                project,
                archive,
                request,
            } => {
                let waited = request
                    .as_ref()
                    .is_none_or(|key| self.project.take_waiting_archive(key));
                if !waited && !request.is_some_and(|key| self.project.take_archive_request(&key)) {
                    return Vec::new();
                }
                let leaves = !waited
                    || matches!(&self.project.panel, ProjectPanel::ReviewArchive { project: id, .. } if *id == project);
                if let Some(archive) = archive {
                    self.in_hand
                        .organization
                        .remember(Undo::ArchiveProject { project, archive });
                } else {
                    self.in_hand.organization.dismiss();
                }
                let mut effects = vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer];
                if leaves {
                    self.leave_archive(&mut effects);
                }
                effects
            }
            AgentEvent::Error {
                request: Some(key),
                message,
                ..
            } if self.project.take_waiting_archive(&key) => {
                self.state.show_error(message);
                vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]
            }
            AgentEvent::Error {
                request: Some(key),
                message,
                ..
            } if key.starts_with("archive-") => {
                if !self.project.archive_error(&key) {
                    return Vec::new();
                }
                if self.project.is_open() {
                    self.project.error = Some(message);
                } else {
                    self.state.show_error(message);
                }
                vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]
            }
            AgentEvent::Kept {
                request: Some(ref key), ..
            } if self.project.take_waiting_archive(key) || self.project.take_archive_request(key) => {
                vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]
            }
            AgentEvent::Transcript { thread, markdown }
                if matches!(&self.project.panel,
                ProjectPanel::ArchivedThread { thread: id, .. } if thread == *id) =>
            {
                if let ProjectPanel::ArchivedThread { transcript, .. } = &mut self.project.panel {
                    *transcript = Some(markdown.into());
                }
                vec![AgentEffect::NotifyDrawer]
            }
            AgentEvent::RowRefused { thread, message } | AgentEvent::EndRefused { thread, message, .. } if matches!(&self.project.panel, ProjectPanel::ArchivedThread { thread: id, .. } if thread == *id) =>
            {
                self.project.error = Some(message);
                vec![AgentEffect::NotifyDrawer]
            }
            AgentEvent::EndRefused {
                code: ErrorCode::ProjectError,
                message,
                ..
            } => {
                self.state.show_error(message);
                vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]
            }
            AgentEvent::PairedThreads { serial, outcome } => self.project.hear_paired(serial, outcome),
            AgentEvent::LinkedProject { serial, outcome } => self.project.linked.hear(serial, outcome),
            AgentEvent::LaunchFinished { key, outcome } => {
                let mut effects = vec![AgentEffect::NotifyDrawer];
                if let Some(recovery) = self.in_hand.launch.finish(&key, outcome) {
                    self.recover_launch(recovery, &mut effects);
                }
                effects
            }
            AgentEvent::Forked { key, thread, origin } => {
                let mut effects = vec![AgentEffect::NotifyDrawer];
                let resolved = self.in_hand.forks.resolved(&key, &origin, &self.state);
                if resolved.matched {
                    if let Some(draft) = resolved.edit_draft.filter(|text| !text.is_empty()) {
                        self.composer.drafts.insert(thread.clone(), draft);
                    }
                    if resolved.open && self.drawer_up && !self.project_form_open() && !self.state.sending() {
                        let opened = self.apply_action(ThreadAction::Open(thread.clone()), &mut effects);
                        if opened && self.state.thread() == Some(thread.as_str()) {
                            effects.push(AgentEffect::Focus(FocusTarget::Composer));
                        }
                    }
                }
                effects
            }
            AgentEvent::Error {
                request: Some(ref key),
                ref code,
                ref message,
            } if code.as_str() != crate::agent::types::DISCONNECTED && self.in_hand.forks.failed(key) => {
                self.state.show_error(message.clone());
                let mut effects = vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer];
                if self.drawer_up && !self.state.list_view() && !self.project_form_open() {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
                effects
            }
            AgentEvent::DraftStorage { key, saved } => self.drafts_saved(key, saved),
            AgentEvent::DraftRetired(key) => self.resolve_draft(&key, None, true),
            AgentEvent::DraftResolved { key, thread } => self.resolve_draft(&key, thread, false),
            AgentEvent::Error {
                request: Some(ref key), ..
            } if self.composer.checking_receipt && self.composer.pending_key() == Some(key.as_str()) => {
                self.composer.checking_receipt = false;
                vec![AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]
            }
            AgentEvent::Error {
                request: Some(key),
                code,
                message,
            } if self.composer.pending_key() == Some(key.as_str()) || self.state.unanswered_send(&key).is_some() => {
                self.send_refused(key, code, message)
            }
            AgentEvent::Error {
                request: Some(ref id), ..
            } if self.state.answered_opening(id) && self.state.thread() != Some(id) => Vec::new(),
            AgentEvent::Sent { ref thread, .. } | AgentEvent::MessageSaved { ref thread, .. }
                if self.answers_elsewhere(thread) =>
            {
                self.answered_elsewhere(&event)
            }
            event => self.update_event(event),
        };
        if self.project.archive_waits(self.state.threads()) {
            self.leave_archive(&mut effects);
        }
        if let Some(thread) = archived_open {
            effects.extend(self.update_event(AgentEvent::Lifecycle {
                thread,
                deleted: false,
                warning: None,
                announced: true,
            }));
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread: None }));
        }
        if selection_changed {
            self.keep_selection();
        }
        if undo_visible && self.in_hand.organization.label(&self.state, &self.project).is_none() {
            self.in_hand.organization.dismiss();
        }
        self.mark_visible_thread_seen(&mut effects);
        self.cancel_closed_inspection(inspection, &mut effects);
        self.tend_folders(&mut effects);
        self.cancel_secret_send(&mut effects);
        self.composer
            .save_changes(&self.state, &self.in_hand, &self.project.linked.drafts, &mut effects);
        effects.append(&mut guidance);
        effects
    }

    pub(crate) fn check_secrets(
        &self,
        values: &std::collections::BTreeMap<String, crowbar_protocol::lever::SecretValue>,
    ) -> Result<(), &'static str> {
        if !self.composer_visible() || !self.accepts_files() || self.state.takes_text_only() {
            return Err("Open a message that accepts attachments.");
        }
        let key = self.current_draft_key();
        self.composer.secrets.check(&key, self.current_draft(), values)?;
        if self
            .composer
            .attachment_text(&key)
            .any(|text| values.values().any(|value| text.contains(value.as_str())))
        {
            return Err("Keep the secret out of quotes, comments, file names and paths.");
        }
        Ok(())
    }

    fn clear_ended_secrets(&mut self, event: &AgentEvent) {
        match event {
            AgentEvent::Stopped { thread, .. } if self.in_hand.stopping.contains(thread) => {}
            AgentEvent::Stopped { thread, .. } | AgentEvent::Lifecycle { thread, .. } => {
                self.composer.clear_secret_values(Some(thread));
            }
            AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. } => {
                for row in threads.iter().filter(|row| row.archived) {
                    self.composer.clear_secret_values(Some(&row.thread));
                }
                if let AgentEvent::ThreadChanges { removed, .. } = event {
                    for id in removed {
                        self.composer.take_secret_labels(id);
                    }
                }
            }
            AgentEvent::Projects(..) | AgentEvent::ProjectArchived { .. } => {
                let archived = |project: &str| match event {
                    AgentEvent::Projects(hidden, ..) => hidden.iter().any(|p| p.id == project && p.archive.is_some()),
                    AgentEvent::ProjectArchived { project: id, .. } => id == project,
                    _ => false,
                };
                let owners: Vec<_> = self
                    .composer
                    .unsent_threads
                    .iter()
                    .filter(|draft| draft.project.as_ref().is_some_and(|p| archived(&p.id)))
                    .map(|draft| draft.id.clone())
                    .chain(
                        self.state
                            .threads()
                            .iter()
                            .filter(|t| t.project.as_deref().is_some_and(archived))
                            .map(|t| t.thread.clone()),
                    )
                    .collect();
                for id in owners {
                    self.composer.clear_secret_values(Some(&id));
                }
            }
            _ => {}
        }
    }

    fn cancel_secret_send(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.composer.waiting_for_cleared_secret() {
            self.composer.waiting_for_save = None;
            self.cancel_before_send(
                self.composer.pending_thread().map(str::to_owned),
                "A secret was removed. Check the message before sending again.",
                effects,
            );
        }
    }

    fn cancel_closed_inspection(&self, inspection: Option<String>, effects: &mut Vec<AgentEffect>) {
        if let Some(key) = inspection
            && self.project.goals().is_none()
            && !effects.iter().any(|effect| {
                matches!(effect,
                AgentEffect::SendLeverCommand(AgentCommand::CancelIntegration(id)) if id == &key)
            })
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::CancelIntegration(key)));
        }
    }

    fn tend_folders(&mut self, effects: &mut Vec<AgentEffect>) {
        if let Some((folder, source)) = self.composer.working_folder(&self.state) {
            if self.state.cwd() == Some(folder.as_str()) {
                self.state.work_in(folder, source);
            } else {
                self.move_draft(|state| state.work_in(folder, source), effects);
            }
        }
        self.composer.tend_folders(&self.state, self.drawer_up, effects);
    }

    fn leave_archive(&mut self, effects: &mut Vec<AgentEffect>) {
        if matches!(
            self.project.panel,
            ProjectPanel::ReviewArchive { .. }
                | ProjectPanel::Archived
                | ProjectPanel::ArchivedProject(_)
                | ProjectPanel::ArchivedThread { .. }
        ) {
            self.project.close();
            if self.drawer_up {
                effects.push(AgentEffect::Focus(
                    if self.state.list_view() || self.state.needs_first_run_card() {
                        FocusTarget::Surface
                    } else {
                        self.in_hand.focus(&self.state)
                    },
                ));
            }
        }
    }

    fn keep_selection(&mut self) {
        use super::Selection;
        let history = &mut self.in_hand.history;
        if !self.state.list_view() && self.in_hand.before_visit.is_none() {
            let (selection, project) = if let Some(id) = self.state.thread() {
                let project = self
                    .state
                    .threads()
                    .iter()
                    .find(|t| !t.archived && t.thread == id)
                    .and_then(|t| t.project.as_deref());
                let guarded = self
                    .in_hand
                    .conversation
                    .as_ref()
                    .filter(|(thread, _)| thread == id)
                    .map(|(_, project)| project.as_str());
                (Some(Selection::for_thread(id, guarded)), project)
            } else {
                let draft = self
                    .composer
                    .active_unsent
                    .as_ref()
                    .filter(|id| self.composer.unsent_threads.iter().any(|d| &d.id == *id));
                (
                    draft.cloned().map(Selection::Draft),
                    self.state.draft_project().map(|p| p.id.as_str()),
                )
            };
            if let Some(id) = project {
                if let Some(row) = &selection
                    && history.last.get(id) != Some(row)
                {
                    history.last.insert(id.to_owned(), row.clone());
                    history.visit(id);
                } else if history.selected != selection {
                    history.visit(id);
                }
            }
            history.selected = selection;
        }
    }

    fn drafts_saved(&mut self, key: Option<String>, saved: bool) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        self.project
            .linked
            .saved(key.as_deref(), saved, self.state.connected(), &mut effects);
        let changed = self.composer.save_failed == saved;
        self.composer.save_failed = !saved;
        if key.is_some()
            && self.composer.pending_key() == key.as_deref()
            && let Some(effect) = self.composer.waiting_for_save.take()
        {
            let from = self.composer.pending_thread().map(str::to_owned);
            if !saved {
                self.cancel_before_send(
                    from,
                    "Could not save this draft. Check local storage and try again.",
                    &mut effects,
                );
            } else if !self.state.connected() || !self.state.sends_from(from.as_deref()) {
                self.cancel_before_send(
                    from,
                    "Lever disconnected before sending. Try again when it reconnects.",
                    &mut effects,
                );
            } else {
                effects.push(effect);
            }
        }
        if changed {
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
        }
        effects
    }

    fn in_view(&self, thread: Option<&str>) -> bool {
        match thread {
            Some(thread) => self.state.thread() == Some(thread),
            None => {
                self.state.thread().is_none()
                    && !self.state.list_view()
                    && self
                        .composer
                        .sent_draft()
                        .is_none_or(|draft| draft == self.composer.active_key(&self.state))
            }
        }
    }

    fn sent_from(&self, thread: &str) -> Option<Option<String>> {
        if let Some(sent) = self.state.send_that_became(thread) {
            return Some(sent.thread.clone());
        }
        let own = Some(thread);
        let from = [own, None]
            .into_iter()
            .find(|from| self.composer.submission_from(*from).is_some())?;
        Some(from.map(str::to_owned))
    }

    fn answers_elsewhere(&self, thread: &str) -> bool {
        self.sent_from(thread).map_or_else(
            || self.state.thread().is_some_and(|open| open != thread),
            |from| !self.in_view(from.as_deref()),
        )
    }

    fn send_refused(&mut self, key: String, code: ErrorCode, message: String) -> Vec<AgentEffect> {
        let keyed = self.composer.pending_key() == Some(&key);
        let from = if keyed {
            self.composer.pending_thread().map(str::to_owned)
        } else {
            self.state.unanswered_send(&key).and_then(|sent| sent.thread.clone())
        };
        if !keyed && from.is_some() {
            self.composer.forget_submission(from.as_deref());
        }
        let mut effects = Vec::new();
        self.shares
            .revoke_unsent_shares(&self.state, from.as_deref(), &mut effects);
        if self.in_view(from.as_deref()) {
            effects.extend(self.update_event(AgentEvent::Error {
                request: Some(key),
                code,
                message,
            }));
            return effects;
        }
        self.state.end_sending(from.as_deref());
        if keyed && code.as_str() != crate::agent::types::DISCONNECTED {
            self.composer.request_receipt(&self.state, &mut effects);
        }
        let title = from.map_or_default(|thread| self.thread_title(&thread));
        self.state
            .show_error(if keyed && code.as_str() == crate::agent::types::DISCONNECTED {
                "Delivery in another conversation is unconfirmed. Lever will check when it reconnects.".into()
            } else if title.is_empty() {
                format!("A message in another thread was not sent. It is still in its message box. {message}")
            } else {
                format!("The message in “{title}” was not sent. It is still in its message box. {message}")
            });
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
        effects
    }

    fn answered_elsewhere(&mut self, answer: &AgentEvent) -> Vec<AgentEffect> {
        let (AgentEvent::Sent { thread, .. } | AgentEvent::MessageSaved { thread, .. }) = answer else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        if let Some(from) = self.sent_from(thread) {
            self.state.end_sending(from.as_deref());
            self.shares.sent(&self.state, thread, from.is_none(), &mut effects);
            self.acknowledge_message(from.as_deref(), thread, false);
        }
        effects.push(AgentEffect::SendLeverCommand(match self.state.thread() {
            Some(open) => AgentCommand::RememberThread(ThreadSource::for_thread(
                open.to_owned(),
                self.in_hand.conversation_for(open),
            )),
            None => AgentCommand::Select { thread: None },
        }));
        if self.state.configured() && !self.state.harness_started() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
        }
        effects.extend([
            AgentEffect::RefreshWindows,
            AgentEffect::SyncAgentView,
            AgentEffect::NotifyDrawer,
        ]);
        effects
    }

    fn refresh_after_refusal(&mut self, effects: &mut Vec<AgentEffect>) {
        let rejected = self.state.error().map(str::to_owned);
        self.refresh_project_start(effects);
        if let Some(message) = rejected {
            self.state.show_error(message);
        }
    }

    fn cancel_before_send(&mut self, from: Option<String>, message: &str, effects: &mut Vec<AgentEffect>) {
        let from = from.as_deref();
        self.composer.forget_submission(from);
        self.composer.checking_receipt = false;
        self.shares.restore_unsent_picks(from);
        self.shares.revoke_unsent_shares(&self.state, from, effects);
        self.state.end_sending(from);
        self.state.share_grant_failed(None, message.to_owned());
        self.refresh_after_refusal(effects);
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
    }

    fn resolve_draft(&mut self, key: &str, thread: Option<String>, retired: bool) -> Vec<AgentEffect> {
        if self.composer.pending_key() != Some(key) || self.composer.waiting_for_save.is_some() {
            return Vec::new();
        }
        self.composer.checking_receipt = false;
        if let Some(owner) = self.composer.pending_thread().map(str::to_owned) {
            return self.resolve_goal_message(&owner, thread.as_deref(), retired);
        }
        self.state.end_sending(None);
        let mut effects = Vec::new();
        let active = !self.composer.receipt_for_other_draft(&self.state);
        if let Some(thread) = thread {
            let conversation = self
                .composer
                .pending_owner()
                .and_then(|owner| self.composer.conversation_project(owner))
                .map(str::to_owned);
            self.acknowledge_message(None, &thread, false);
            if active && self.project_form_open() && !self.project.picking_destination() {
                self.show_thread(ThreadSource::for_thread(thread, conversation), false, &mut effects);
                self.reconcile_ui(&mut effects);
            } else if active {
                self.open_source(ThreadSource::for_thread(thread, conversation), &mut effects);
            } else if self.composer_visible()
                && self.state.thread() == Some(&thread)
                && self.asks.pending_question.is_none()
                && let Some(text) = self.composer.drafts.get(&thread)
                && text != &self.composer.current_draft
            {
                self.composer.set_composer_text_only(text.clone(), &mut effects);
            }
        } else if retired {
            let next = self.composer.acknowledge(None, None, false);
            if active {
                if let Some(text) = next {
                    self.composer.set_composer_text_only(text, &mut effects);
                }
                self.state.show_error(
                    "Lever accepted your message. The conversation was moved or deleted. Open the project again.",
                );
            }
        } else if let Some(submitted) = self.composer.forget_submission(None) {
            self.composer.prune_unsent_if_empty(&submitted.owner);
            if active && self.state.error().is_none() {
                self.state
                    .show_error("The first message was not sent. Send it again when ready.");
            }
        }
        effects.extend([AgentEffect::SyncAgentView, AgentEffect::RefreshWindows]);
        effects
    }

    fn resolve_goal_message(&mut self, owner: &str, destination: Option<&str>, retired: bool) -> Vec<AgentEffect> {
        let mut effects = vec![
            AgentEffect::SyncAgentView,
            AgentEffect::RefreshWindows,
            AgentEffect::NotifyDrawer,
        ];
        self.state.end_sending(Some(owner));
        let active = self.state.thread() == Some(owner);
        if destination == Some(owner) || retired {
            let current = active && self.asks.pending_question.is_none();
            self.shares.sent(&self.state, owner, false, &mut effects);
            if let Some(text) = self.acknowledge_message(Some(owner), owner, current)
                && current
            {
                self.composer.set_composer_text_only(text, &mut effects);
            }
            if retired && active {
                self.state.show_error(
                    "Lever accepted your message. The conversation was moved or deleted. Open the project again.",
                );
            }
        } else if destination.is_none() {
            self.composer.forget_submission(Some(owner));
            if active && self.state.error().is_none() {
                self.state
                    .show_error("The goal message was not sent. Check the goal before trying again.");
            }
        } else if active {
            self.state
                .show_error("Could not confirm delivery to this conversation. Check the project before sending again.");
        }
        effects
    }

    fn return_history(
        &mut self,
        source: Option<Box<super::super::types::ResumedThread>>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let destination = source
            .zip(self.search_origin())
            .filter(|(s, origin)| origin.thread() == s.thread);
        let Some(Visit::Search {
            origin: Origin { place, .. },
            previous,
            request,
            ..
        }) = self.in_hand.before_visit.as_mut()
        else {
            return;
        };
        let Some((source, origin)) = destination else {
            self.apply_action(ThreadAction::List, effects);
            self.in_hand.before_list = None;
            return;
        };
        let previous = previous.take();
        let request = request.take();
        if let Some(place) = *place {
            self.in_hand.remember(source.thread.clone(), place);
        }
        self.project.close();
        self.show_visited_thread(origin, effects);
        self.in_hand.before_visit = previous.map(|visit| *visit);
        self.asks.restore_place(request.as_ref(), &self.state, &source);
        effects.push(AgentEffect::Focus(self.in_hand.focus(&self.state)));
        effects.extend(self.update_event(AgentEvent::Resumed(*source)));
    }

    fn conversation_changed(&self, event: &AgentEvent) -> bool {
        let Some((thread, project)) = &self.in_hand.conversation else {
            return false;
        };
        match event {
            AgentEvent::Connected {
                resumed: None,
                preserved_thread: None,
                ..
            } => true,
            AgentEvent::Error {
                code: ErrorCode::NoThread,
                request: Some(id),
                ..
            } => id == thread,
            AgentEvent::ThreadChanges { removed, .. } if removed.contains(thread) => true,
            AgentEvent::Threads { threads, .. } | AgentEvent::ThreadChanges { threads, .. } => {
                threads.iter().any(|row| {
                    row.thread == *thread
                        && !row.archived
                        && (!row.conversation || row.project.as_ref() != Some(project))
                })
            }
            _ => false,
        }
    }

    fn leave_conversation(&mut self, effects: &mut Vec<AgentEffect>) {
        self.asks.put_away(&mut self.composer.drafts);
        self.composer.set_composer_text_only("", effects);
        if let Some((_, project)) = &self.in_hand.conversation {
            self.in_hand.history.list.focus = Some(format!("project-heading:{project}"));
        }
        self.in_hand.leave_thread();
        self.in_hand.history.selected = None;
        self.state.select_thread(None);
        self.state.enter_list_view();
        self.state
            .show_error("The project conversation changed. Open the project again.");
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread: None }));
        effects.push(AgentEffect::SyncAgentView);
    }

    fn update_event(&mut self, event: AgentEvent) -> Vec<AgentEffect> {
        if matches!(&event, AgentEvent::Resumed(record) | AgentEvent::Recovered(record) if self.state.thread() != Some(&record.thread))
        {
            return Vec::new();
        }
        if matches!(&event, AgentEvent::HomeOffer(_))
            && self.state.cwd().is_some()
            && self.state.cwd() != self.project.browse_home.as_deref()
        {
            return Vec::new();
        }
        let mut resume_start = None;
        let mut failed_start = None;
        let refusal = self
            .fetches
            .start_refused()
            .then(|| self.state.error().map(str::to_owned));
        let mut resume_send = None;
        match &event {
            AgentEvent::Commands {
                thread,
                instance,
                known,
                ..
            } => {
                resume_send =
                    self.fetches
                        .commands_arrived(&self.state, thread.as_deref(), instance.as_deref(), *known);
            }
            AgentEvent::CommandFallback { thread, instance, .. } => {
                resume_send = self
                    .fetches
                    .commands_arrived(&self.state, Some(thread), instance.as_deref(), true);
            }
            AgentEvent::Catalog { scope, .. } if *scope != self.state.catalog_scope() || !self.state.connected() => {
                return Vec::new();
            }
            AgentEvent::Catalog { scope, instance, reply }
                if instance.is_none() || instance.as_deref() == self.state.active_instance() =>
            {
                if let AgentEvent::Error { message, .. } = reply.as_ref() {
                    failed_start = self.fetches.checking_start().then(|| message.clone());
                    self.fetches.cancel_start();
                } else {
                    resume_start = self.fetches.resume_start(scope);
                }
            }
            AgentEvent::Disconnected | AgentEvent::Error { .. } => {
                if let AgentEvent::Error { message, .. } = &event {
                    failed_start = self.fetches.checking_start().then(|| message.clone());
                }
                self.fetches.cancel_start();
                self.fetches.commands_failed();
            }
            _ => {}
        }
        self.composer.keep_removed_quotes_in_front(&self.state);
        let mut effects = Vec::new();
        let opening_task = matches!(event, AgentEvent::DecisionSource { .. });
        let event = match event {
            AgentEvent::RequestSource { link, source } => {
                let Some(source) = self.receive_decision(link.into(), source, &mut effects) else {
                    return effects;
                };
                AgentEvent::Resumed(*source)
            }
            AgentEvent::DecisionSource { link, source } => {
                if link.target.group().is_none() {
                    return effects;
                }
                let Some(source) = self.receive_decision(link, source, &mut effects) else {
                    return effects;
                };
                AgentEvent::Resumed(*source)
            }
            other => other,
        };
        if self
            .unfolded
            .changes
            .as_ref()
            .is_some_and(|open| open.stale(&self.state, &event))
        {
            self.unfolded.changes = None;
        }
        self.shares
            .check_destinations(&self.state, &self.project, &event, &mut effects);
        match event {
            AgentEvent::FilesReviewed { serial, result } => {
                if let Some(view) = self.unfolded.changes.as_mut()
                    && self.state.thread() == Some(&view.thread)
                    && view.receive_files(serial, result)
                {
                    effects.push(AgentEffect::NotifyDrawer);
                }
                return effects;
            }
            AgentEvent::Changes {
                thread,
                turn,
                file,
                files,
                diff,
            } => {
                if self.state.thread() == Some(&thread)
                    && let Some(view) = self.unfolded.changes.as_mut()
                    && view.thread == thread
                    && view.turn == turn
                    && view.receive(file, files, diff)
                {
                    effects.push(AgentEffect::NotifyDrawer);
                }
                return effects;
            }
            AgentEvent::CloneChecked(request, result) => {
                self.project.clone_checked(request, result, &mut effects);
                effects.push(AgentEffect::NotifyDrawer);
                return effects;
            }
            AgentEvent::CloneFinished(job, result) => {
                self.project.finish_clone(job, result, &self.state, &mut effects);
                effects.push(AgentEffect::NotifyDrawer);
                return effects;
            }
            AgentEvent::Projects(hidden, mut projects, home) => {
                self.composer.invalidate_reviews(None, None, &mut effects);
                self.project.hidden = hidden.into();
                if home.is_some() {
                    self.project.browse_home = home;
                }
                self.in_hand.history.refresh(&mut projects, &self.project.hidden);
                self.state.refresh_project_label(&projects);
                for draft in &mut self.composer.unsent_threads {
                    if let Some(saved) = &mut draft.project {
                        saved.refresh_label(&projects);
                    }
                }
                self.project.saved = projects.into();
                if self.project.panel == ProjectPanel::Hidden
                    && !self.project.hidden.iter().any(|row| row.archive.is_none())
                {
                    self.project.open(super::ProjectPanel::Add, &mut effects);
                }
                self.project.received_projects = true;
                self.project.check_goals(&self.state, true, &mut effects);
                if let Some(notes) = self.project.notes_mut() {
                    notes.ask(&mut effects);
                }
                let visiting = self
                    .in_hand
                    .before_visit
                    .as_mut()
                    .and_then(Visit::draft_mut)
                    .or_else(|| self.in_hand.before_list.as_mut()?.input.as_deref_mut());
                self.composer.refresh_projects(&self.project, &self.state, visiting);
                self.refresh_project_start(&mut effects);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return effects;
            }
            AgentEvent::Dirs(listing) => {
                self.project.finish_browsing(Ok(listing), &mut effects);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return effects;
            }
            AgentEvent::Error {
                code: ErrorCode::ProjectError,
                request: None,
                message,
            } if self.project.browse_loading || self.project.saving => {
                if self.project.browse_loading {
                    self.project.finish_browsing(Err(message), &mut effects);
                } else {
                    self.project.saving = false;
                    self.project.error = Some(message);
                }
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return effects;
            }
            AgentEvent::FilesEdited(notice) => {
                self.composer.files_edited();
                self.composer.invalidate_reviews(None, notice.as_ref(), &mut effects);
                self.project.goal_files_edited(&mut effects);
                return effects;
            }
            AgentEvent::CopiesChecked { key, result } if key.starts_with("goal-result-") => {
                self.project.goal_inspected(&key, result, &mut effects);
                return effects;
            }
            AgentEvent::Goals(event) => {
                if let GoalsEvent::Changed {
                    project,
                    thread,
                    notice,
                } = &event
                {
                    self.composer
                        .invalidate_reviews(Some((project, thread)), notice.as_ref(), &mut effects);
                }
                self.project.hear_goals(event, &self.state, &mut effects);
                return effects;
            }
            AgentEvent::Error {
                request: Some(request),
                message,
                code,
            } if request.starts_with("goals-") || self.project.goal_save_pending(&request) => {
                let message = if matches!(code, ErrorCode::ProjectChanged) && self.project.goal_save_pending(&request) {
                    "The conversation was unavailable when Lever checked this save.".into()
                } else {
                    message
                };
                let failed = GoalsEvent::Failed {
                    request,
                    message,
                    unconfirmed: matches!(code, ErrorCode::StorageError | ErrorCode::ProjectChanged)
                        || code.as_str() == crate::agent::types::DISCONNECTED,
                };
                self.project.hear_goals(failed, &self.state, &mut effects);
                return effects;
            }
            AgentEvent::Notes(event) => {
                self.project.hear_notes(event, &mut self.state, &mut effects);
                return effects;
            }
            AgentEvent::Error {
                request: Some(request),
                message,
                ..
            } if self.project.note_drafts.waits_for(&request) => {
                let refused = NotesEvent::Answered(request, NoteReply::Refused(message));
                self.project.hear_notes(refused, &mut self.state, &mut effects);
                return effects;
            }
            AgentEvent::Error {
                request: None, message, ..
            } if self.project.notes().is_some_and(|notes| notes.reading) => {
                if let Some(notes) = self.project.notes_mut() {
                    notes.unread(message, &mut effects);
                }
                return effects;
            }
            AgentEvent::ProjectSaved(project) => {
                if let Some(id) = &project {
                    self.in_hand.history.visit(id);
                }
                self.project.finish_save(project, &mut self.state, &mut effects);
                effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                return effects;
            }
            _ => {}
        }
        // Reclassify `EndRefused` as an open-thread `Error` or `RowRefused` before handling.
        let mut event = self.state.placed(event);
        if let AgentEvent::Error {
            code: ErrorCode::ProjectError,
            request: Some(key),
            message,
        } = &mut event
            && self.state.unanswered_send(key).is_some()
            && self.project.can_recover_folder(&self.state)
        {
            message.push_str(" Press Ctrl+Shift+P and choose Recover folder.");
        }
        if let AgentEvent::ThreadUpdated {
            thread, cwd: Some(_), ..
        } = &event
        {
            self.shares.forget_ended_thread(thread, &mut effects);
            if self.state.thread() == Some(thread) {
                self.fetches.forget_commands();
            }
        }
        if matches!(
            event,
            AgentEvent::Instances(_) | AgentEvent::ModeSet { .. } | AgentEvent::Resumed(_) | AgentEvent::Recovered(_)
        ) {
            self.fetches.forget_delegate_targets();
        }
        if let AgentEvent::ThreadRestored(thread) = &event
            && matches!(&self.project.panel, ProjectPanel::ArchivedThread { thread: id, project: None, .. } if thread == id)
        {
            self.leave_archive(&mut effects);
        }
        if let AgentEvent::Lifecycle { thread, deleted, .. } = &event {
            self.composer.dismissed_suggestions.remove(thread);
            if self.project.choosing_for() == Some(thread.as_str()) {
                self.project.close();
            }
            if self.state.thread() == Some(thread.as_str()) {
                self.composer.set_composer_text_only("", &mut effects);
            }
            self.forget_ended_thread(thread, *deleted, &mut effects);
        }
        let is_sent = matches!(event, AgentEvent::Sent { .. } | AgentEvent::MessageSaved { .. });
        let sent_from = match &event {
            AgentEvent::Sent { thread, .. } | AgentEvent::MessageSaved { thread, .. } => self.sent_from(thread),
            _ => None,
        };
        let refuses_send = matches!(&event, AgentEvent::Error { request: Some(key), code, .. }
            if code.as_str() != crate::agent::types::DISCONNECTED
                && (self.composer.pending_key() == Some(key) || self.state.unanswered_send(key).is_some()));
        let is_disconnected = matches!(event, AgentEvent::Disconnected);
        let connected = matches!(event, AgentEvent::Connected { .. });
        let pending_on_connect =
            matches!(&event, AgentEvent::Connected { status, .. } if !status.sign_in.pending.is_empty());
        if let AgentEvent::Connected {
            resumed,
            preserved_thread,
            resume_error,
            ..
        } = &mut event
            && self.state.thread().is_none()
            && self.composer.active_unsent.is_some()
            && (resumed.is_some() || preserved_thread.is_some())
        {
            *resumed = None;
            *preserved_thread = None;
            *resume_error = None;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread: None }));
        }
        if (is_disconnected
            || connected
            || matches!(event, AgentEvent::Instances(_))
            || matches!(&event, AgentEvent::Status(status) if status.harnesses.is_empty()))
            && self.state.thread().is_none()
            && !self.state.destination_chosen()
            && let Some(active) = self.composer.active_unsent.as_ref()
            && let Some(draft) = self.composer.unsent_threads.iter().find(|d| &d.id == active).cloned()
        {
            self.composer.restore_selection(&mut self.state, &draft);
        }
        let missing_thread = self.state.thread().is_some()
            && match &event {
                AgentEvent::Connected {
                    resumed: None,
                    preserved_thread: None,
                    ..
                } => {
                    self.visiting_history()
                        || !self.current_draft().is_empty()
                        || self.composer.has_current_content(&self.state)
                }
                AgentEvent::Error {
                    code: ErrorCode::NoThread,
                    request,
                    ..
                } if request.is_none() || refuses_send || request.as_deref() == self.state.thread() => {
                    self.visiting_history()
                }
                _ => false,
            };
        let conversation_changed = self.conversation_changed(&event);
        let leaving_thread = (conversation_changed || missing_thread || matches!(event, AgentEvent::Lifecycle { .. }))
            && !self.state.list_view();
        let is_project_made = matches!(event, AgentEvent::ProjectMade { .. });
        let is_error = matches!(event, AgentEvent::Error { .. });
        let review_changed = self.in_hand.child.update(&self.state, &event, &mut effects);
        let prev_results = self.in_hand.result_revision;
        let previous_targets = self.mark_revision();
        let was_stopping = self.stopping();
        self.in_hand.on_event(&event, &mut effects);
        self.composer.hear_folders(&event, &self.state, &mut effects);
        let (error_code, error_request) = match &event {
            AgentEvent::Error { code, request, .. } => (Some(code.clone()), request.clone()),
            _ => (None, None),
        };
        let message_slice = match &event {
            AgentEvent::MessageSlice(part) => Some(part.clone()),
            _ => None,
        };
        let resolved_share_request = match &event {
            AgentEvent::ShareRequest { thread, request, .. }
                if self.state.thread() == Some(thread) && request.state != RequestState::Waiting =>
            {
                Some((request.id.clone(), request.state == RequestState::Withdrawn))
            }
            _ => None,
        };
        let should_scroll = matches!(
            event,
            AgentEvent::Message { .. }
                | AgentEvent::TurnShares { .. }
                | AgentEvent::Steered { .. }
                | AgentEvent::Queued { .. }
                | AgentEvent::Act { .. }
                | AgentEvent::Video { .. }
                | AgentEvent::ActOutput { .. }
                | AgentEvent::Thought { .. }
                | AgentEvent::Compaction { .. }
                | AgentEvent::Note { .. }
                | AgentEvent::NoteGone { .. }
                | AgentEvent::Request { .. }
                | AgentEvent::ShareRequest { .. }
                | AgentEvent::Subagent { .. }
                | AgentEvent::SubagentText { .. }
                | AgentEvent::SubagentAct { .. }
                | AgentEvent::Text { .. }
                | AgentEvent::Done { .. }
                | AgentEvent::Stopped { .. }
                | AgentEvent::Failed { .. }
                | AgentEvent::Interrupted { .. }
                | AgentEvent::Resumed(_)
                | AgentEvent::Recovered(_)
                | AgentEvent::Connected { resumed: Some(_), .. }
                | AgentEvent::ThreadMoved { .. }
                | AgentEvent::ThreadUpdated {
                    pending_move: Some(Some(_)),
                    ..
                }
        );
        let turn_ended = matches!(
            event,
            AgentEvent::Done { .. }
                | AgentEvent::Stopped { .. }
                | AgentEvent::Failed { .. }
                | AgentEvent::Interrupted { .. }
        ) || matches!(
            &event,
            AgentEvent::Subagent { subagent, .. } if !subagent.state.is_working()
        );

        let prev_mark = self.state.mark();
        let prev_shows_stop = self.state.mark_shows_stop();
        let was_sign_in_launched = self.state.sign_in_launched();
        let history = matches!(
            event,
            AgentEvent::Connected { resumed: Some(_), .. }
                | AgentEvent::Resumed(_)
                | AgentEvent::Recovered(_)
                | AgentEvent::TaskParent { .. }
                | AgentEvent::EarlierTurns { .. }
        );
        let opening = connected && self.drawer_up && self.state.thread().is_none();
        self.check_opening_decision(&event);
        let earlier = matches!(event, AgentEvent::EarlierTurns { .. });
        let listing = matches!(event, AgentEvent::Threads { .. } | AgentEvent::ThreadChanges { .. });
        let activity = matches!(event, AgentEvent::Activity { .. } | AgentEvent::Lifecycle { .. });
        let wait_changed = matches!(event, AgentEvent::WaitChanged { .. });
        if listing && !self.drawer_up {
            self.in_hand.update_results(&self.state, &event);
        }
        let turn_update = matches!(
            event,
            AgentEvent::Message { .. } | AgentEvent::Request { .. } | AgentEvent::ShareRequest { .. }
        );
        let goal_work = matches!(
            event,
            AgentEvent::Instances(_)
                | AgentEvent::Queued { .. }
                | AgentEvent::TurnChanges { .. }
                | AgentEvent::Task { .. }
                | AgentEvent::TaskParent { .. }
                | AgentEvent::Subagent { .. }
        );
        let place_changed = self.drawer_up
            && self.slash_menu.last_menu_kind == Some(crate::agent::slash::MenuKind::Targets)
            && matches!(&event, AgentEvent::Task { task, .. }
                if (task.state.is_active() && !task.independent)
                    != self.state.active_tasks().any(|old| old.id == task.id && !old.independent));
        let changed = self.state.apply(event, self.drawer_up);
        if opening_task {
            self.asks.fold_for_task(&self.state);
        }
        if changed && place_changed && self.state.connected() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchDelegateTargets {
                key: self.state.delegate_targets_key(),
            }));
        }
        if conversation_changed {
            self.leave_conversation(&mut effects);
        } else if missing_thread {
            self.state.enter_list_view();
        }
        let refresh_goals = connected || listing || activity || wait_changed || turn_ended || turn_update || goal_work;
        if refresh_goals || is_disconnected || leaving_thread {
            self.project.check_goals(&self.state, refresh_goals, &mut effects);
        }
        if listing {
            self.project.retain_goal_owners(&self.state);
        }
        if activity || listing || turn_ended || history || is_sent || turn_update {
            self.in_hand.update_activity(&self.state, &self.asks);
        }
        let results_changed = self.in_hand.result_revision != prev_results;
        if !self.drawer_up && (listing || activity) && results_changed && self.in_hand.results_empty() {
            self.state.acknowledge_done();
        }
        if listing && self.unfolded.changes.is_some() && self.state.change_turns().next().is_none() {
            self.unfolded.changes = None;
        }
        if earlier
            && changed
            && let Some(command) = self.unfolded.earlier_changes(&self.state)
        {
            effects.push(AgentEffect::SendLeverCommand(command));
        }
        if self
            .in_hand
            .opening_request
            .as_ref()
            .is_some_and(|link| !self.state.decision_waits(link))
        {
            self.in_hand.opening_request = None;
        }
        if opening
            && !self.state.list_view()
            && let Some(thread) = self.state.thread()
            && let Some(text) = self.composer.saved_followup(thread).cloned()
        {
            self.composer.set_composer_text_only(text, &mut effects);
            effects.push(AgentEffect::Focus(self.in_hand.focus(&self.state)));
        }
        if is_error || is_disconnected {
            self.refresh_after_refusal(&mut effects);
        }
        if let Some(why) = refusal.flatten()
            && self.fetches.start_refused()
            && self.state.error().is_none()
        {
            self.refuse(why, &mut effects);
        }
        if let Some(why) = failed_start {
            self.fetches.refuse_start();
            if self.state.error().is_none() {
                self.refuse(why, &mut effects);
            }
        } else if self.fetches.cancel_stale_start(&self.state) {
            self.refuse(
                "The available choices changed. Check them and send again.".into(),
                &mut effects,
            );
        } else if resume_send.as_deref() == Some(self.current_draft())
            && self.composer_visible()
            && !self.project_form_open()
            && self.asks.pending_question.is_none()
        {
            self.send(&mut effects);
        } else if let Some(check) = resume_start
            && self.drawer_up
            && self.state.thread().is_none()
            && !self.state.list_view()
            && (!self.composer.in_conversation_draft() || check.access_unchanged(&self.state))
        {
            self.send(&mut effects);
        }
        if history && self.state.connected() {
            self.goal_detail(&mut effects);
            if changed {
                self.in_hand.restore_history(&self.state, &mut effects);
            }
            if review_changed && let Some(parent) = self.in_hand.child.parent(&self.state) {
                self.in_hand.restore_history(&parent, &mut effects);
            }
        }
        let sign_in_finished =
            self.drawer_up && was_sign_in_launched && !self.state.sign_in_launched() && self.state.error().is_none();
        if changed && turn_ended && self.drawer_up && !self.state.working() {
            self.in_hand.child.check(&self.state, &mut effects);
        }
        let needs_status_refresh = changed && (turn_ended || (is_sent && !self.state.harness_started()));
        if (pending_on_connect || needs_status_refresh) && self.state.configured() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
        }

        let next_mark = self.state.mark();
        let mark_changed = next_mark != prev_mark;
        let stop_changed = self.state.mark_shows_stop() != prev_shows_stop || was_stopping != self.stopping();
        let refresh_mark = mark_changed || stop_changed || previous_targets != self.mark_revision();
        if mark_changed {
            effects.push(AgentEffect::LogMarkChange {
                prev: prev_mark,
                next: next_mark,
            });
        }
        effects.push(AgentEffect::SyncMarkOverlay);
        if refresh_mark {
            effects.push(AgentEffect::NotifyMarkOverlay);
        }

        let mut notify_drawer = review_changed;
        let undoing = self.project.archive_request.is_some() && !self.project.is_open();
        if is_disconnected && self.project.disconnected() {
            if undoing && let Some(message) = self.project.error.take() {
                self.state.show_error(message);
            }
            notify_drawer = true;
        }
        if self.drawer_up {
            if self.project.making()
                && (self.state.list_view() || self.state.thread().is_none())
                && self.project.close()
            {
                notify_drawer = true;
            }
            if leaving_thread && self.state.list_view() {
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            if is_project_made && self.project.making() {
                self.project.close();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                effects.push(AgentEffect::SyncAgentView);
                notify_drawer = true;
            }
        }
        self.shares.share_request_resolved(resolved_share_request, &mut effects);
        if let Some(part) = message_slice
            && let Some((thread, point, kind)) = self.in_hand.forks.on_message_slice(&part, &self.state, &mut effects)
        {
            match kind {
                super::forks::PendingMessageAction::Copy => {
                    self.apply_action(ThreadAction::CopyMessage { thread, point }, &mut effects);
                }
                super::forks::PendingMessageAction::Edit => {
                    self.apply_action(ThreadAction::EditMessage { thread, point }, &mut effects);
                }
            }
            notify_drawer = true;
        }

        if is_disconnected {
            effects.push(AgentEffect::History(HistoryDelivery::Disconnected));
            self.composer.checking_receipt = false;
            let keep = self.composer.waiting_for_save.take().is_none();
            self.composer.submitted.retain(|sent| keep && sent.key.is_some());
            self.shares.disconnected(&self.state, &mut effects);
        }

        if error_code == Some(ErrorCode::MayRepeat)
            && let Some(turn) = self.state.retry_turn().map(|offered| offered.turn)
        {
            self.apply_action(ThreadAction::AskRetry(turn), &mut effects);
        }
        if is_error {
            self.shares
                .lever_refused(error_request.as_deref(), error_code.as_ref(), &mut effects);
        }
        if refuses_send && error_code == Some(ErrorCode::NoThread) && self.state.thread().is_none() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread: None }));
        }
        if connected || (refuses_send && self.composer.pending_key() == error_request.as_deref()) {
            self.composer.request_receipt(&self.state, &mut effects);
        }
        if is_sent {
            self.unfolded.changes = None;
            let new_key = draft_key(&self.state);
            let from = sent_from.flatten();
            self.shares.sent(&self.state, &new_key, from.is_none(), &mut effects);
            if let Some(next) = self.acknowledge_message(from.as_deref(), &new_key, self.drawer_up) {
                self.slash_menu.forget_dismissal_unless_for(&next);
                self.composer.replace_draft(&next);
                effects.push(AgentEffect::SetComposerText(next));
            }
            if let Some(project) = self.in_hand.conversation_for(&new_key) {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::RememberThread(
                    ThreadSource::Project {
                        thread: new_key,
                        project,
                    },
                )));
            }
            effects.push(AgentEffect::RefreshWindows);
            if self.drawer_up {
                effects.push(AgentEffect::ScrollToBottomIfNearBottom);
                notify_drawer = true;
            }
        } else if changed && should_scroll && self.drawer_up {
            effects.push(AgentEffect::ScrollToBottomIfNearBottom);
            notify_drawer = true;
        }

        if let Some(pending) = self.unfolded.pending_subagent.clone() {
            if self.state.list_view() || self.state.thread() != Some(pending.thread.as_str()) || !self.state.connected()
            {
                self.unfolded.pending_subagent = None;
            } else if !self.state.loading() {
                if self.state.find_subagent(&pending.subagent).is_some() {
                    self.unfolded.pending_subagent = None;
                    self.unfolded.changes = None;
                    self.unfolded.open_subagent = Some(pending.subagent);
                    effects.push(AgentEffect::Focus(FocusTarget::Surface));
                } else if let Some(before) = self.state.earlier_before() {
                    if pending.requested_before != Some(before) {
                        if let Some(slot) = self.unfolded.pending_subagent.as_mut() {
                            slot.requested_before = Some(before);
                        }
                        let already_requested = effects.iter().any(|e| {
                            matches!(
                                e,
                                AgentEffect::SendLeverCommand(AgentCommand::EarlierTurns { thread, before: b })
                                    if thread == &pending.thread && *b == before
                            )
                        });
                        if !already_requested {
                            effects.push(AgentEffect::SendLeverCommand(AgentCommand::EarlierTurns {
                                thread: pending.thread,
                                before,
                            }));
                        }
                    }
                } else {
                    self.unfolded.pending_subagent = None;
                }
            }
        }
        self.unfolded.forget_gone_subagents(&self.state);
        self.sync_open_subagent_ask();
        if !self.state.thread_options_available() {
            self.unfolded.header_menu = false;
            self.shares.close_share_menu();
        }
        self.sync_pending_question(&mut effects);
        if !self.state.recovering_work() {
            self.project.note_drafts.settle(&self.state);
        }

        if self.drawer_up {
            self.reconcile_ui(&mut effects);
            if sign_in_finished && !effects.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(true))) {
                effects.push(AgentEffect::AgentKeyboard(true));
            }
        }

        if refresh_mark {
            effects.push(AgentEffect::RefreshWindows);
        } else if (changed || notify_drawer) && self.drawer_up {
            effects.push(AgentEffect::NotifyDrawer);
        }
        self.tell_thread_titles(None, &mut effects);

        effects
    }

    /// Whether the Agent drawer is currently open.
    pub(crate) fn drawer_up(&self) -> bool {
        self.drawer_up
    }

    fn mark_visible_thread_seen(&mut self, effects: &mut Vec<AgentEffect>) {
        let visible = self.drawer_up && !self.panel_covers_thread();
        self.in_hand.mark_thread_in_front_seen(&self.state, visible, effects);
    }

    /// Whether the Agent's surface is open and currently displaying a thread/new-thread composer.
    pub(crate) fn composer_visible(&self) -> bool {
        self.drawer_up
            && !self.state.list_view()
            && !self.state.needs_first_run_card()
            && !self.in_hand.confirm_delete()
            && !self.confirm_promotion()
            && !self.folder_picker_open()
    }

    pub(crate) fn accepts_input(&self, pending: &super::PendingIntake) -> bool {
        self.composer_visible()
            && self.matches_draft_target(&pending.target)
            && self.composer.still_pending(&pending.target)
            && self.input_question() == pending.question
    }

    pub(crate) fn has_live_shimmer(&self) -> bool {
        if !self.drawer_up
            || !self.state.configured()
            || !self.state.connected()
            || self.in_hand.confirm_delete()
            || self.project_form_open()
            || self.folder_picker_open()
        {
            return false;
        }
        let changes_open = self
            .unfolded
            .changes
            .as_ref()
            .is_some_and(|v| self.state.thread() == Some(v.thread.as_str()));
        let turn_shimmer = !changes_open
            && (self
                .state
                .has_active_turn_shimmer(&self.unfolded.collapsed_live_footers)
                || self.open_subagent_showing().is_some_and(|id| {
                    !self.unfolded.collapsed_subagent_footers.contains(id) && self.state.has_subagent_shimmer(id)
                }));
        let wait_shimmer = !self.confirm_promotion() && self.state.has_active_wait_shimmer();
        turn_shimmer || wait_shimmer
    }

    pub(crate) fn edit_subagent(&mut self, target: &crate::agent::types::SubagentTarget, text: String) {
        if self.open_subagent_showing() == Some(&target.id) {
            self.unfolded.subagent_drafts.edit(&self.state, target, text);
        }
    }

    /// The native subagent ID currently open in a pane for the active thread.
    pub(crate) fn open_subagent_showing(&self) -> Option<&str> {
        self.unfolded.showing_subagent(&self.state)
    }

    /// Whether `AgentIntent::Dismiss` would navigate from a delegated child back to its parent.
    pub(crate) fn dismiss_returns_to_parent(&self) -> bool {
        !self.folder_picker_open()
            && !self.unfolded.header_menu
            && !self.shares.share_menu_open()
            && !self.in_hand.confirm_delete()
            && !self.confirm_promotion()
            && !self.project_form_open()
            && self.menu().is_none()
            && self.unfolded.changes.is_none()
            && self.unfolded.open_subagent.is_none()
            && self.unfolded.pending_subagent.is_none()
            && self.suggestion().is_none()
            && self.state.beside_parent().is_some()
    }

    /// Handles an intent from the person or shell.
    pub(crate) fn handle_intent(&mut self, intent: AgentIntent) -> Vec<AgentEffect> {
        if let AgentIntent::DraftAt { text, caret } = &intent
            && text == &self.composer.current_draft
        {
            let mut effects = Vec::new();
            if self.composer.caret != *caret {
                self.composer.caret = *caret;
                self.slash_menu.moved_caret();
                if self.slash_menu.last_menu_kind.is_some() || self.menu().is_some() {
                    self.reconcile_ui(&mut effects);
                }
                effects.push(AgentEffect::NotifyDrawer);
            }
            return effects;
        }
        if self.state.stopping(self.stopping_threads())
            && matches!(
                intent,
                AgentIntent::Enter
                    | AgentIntent::AskToggleCollapsed
                    | AgentIntent::AnswerWaiting(_)
                    | AgentIntent::AnswerSecret { .. }
                    | AgentIntent::OpenSecretUrl(_)
                    | AgentIntent::AnswerThread { .. }
                    | AgentIntent::AnswerNote { .. }
                    | AgentIntent::AnswerRequest { .. }
                    | AgentIntent::AnswerShare { .. }
                    | AgentIntent::QuestionAdvance { .. }
                    | AgentIntent::QuestionDismiss { .. }
                    | AgentIntent::QuestionPrevious { .. }
                    | AgentIntent::QuestionToggleOption { .. }
            )
        {
            return Vec::new();
        }
        let inspection = self.project.goals().and_then(|panel| panel.inspection.clone());
        let mut effects = self.update_intent(intent);
        self.cancel_closed_inspection(inspection, &mut effects);
        if !matches!((&self.in_hand.history.selected, self.state.thread()),
            (Some(selection), Some(current)) if selection.thread() == Some(current) &&
                selection.conversation() == self.in_hand.conversation.as_ref().map(|(_, project)| project.as_str()))
        {
            self.keep_selection();
        }
        self.tend_folders(&mut effects);
        self.cancel_secret_send(&mut effects);
        self.composer
            .save_changes(&self.state, &self.in_hand, &self.project.linked.drafts, &mut effects);
        effects
    }

    fn drawer_focus(&self) -> FocusTarget {
        if self.state.list_view() && self.in_hand.history.list.focus.is_some() {
            FocusTarget::List
        } else if self.state.list_view() || self.state.needs_first_run_card() {
            FocusTarget::Surface
        } else {
            self.in_hand.focus(&self.state)
        }
    }

    fn edit_draft(&mut self, caret: Option<usize>, mut text: String, effects: &mut Vec<AgentEffect>) {
        let accepted = self.filter_draft_text(&mut text, effects);
        let caret = if accepted { caret } else { Some(text.len()) };
        let text_changed = text != self.composer.current_draft;
        if self.composer.caret != caret || text_changed {
            self.slash_menu.input_changed();
            self.composer.caret = caret;
        }
        if !text_changed {
            self.reconcile_ui(effects);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        effects.push(AgentEffect::ScrollToBottomIfNearBottom);
        if accepted && !self.inserting_text() {
            self.clear_input_notice();
        }
        if let Some(pq) = &mut self.asks.pending_question {
            let active_qid = self
                .state
                .turns()
                .iter()
                .find(|t| t.turn == pq.link.turn)
                .and_then(|t| t.requests.iter().find(|r| r.id == pq.link.request))
                .and_then(|r| r.questions.get(pq.question_index))
                .map(|q| q.id.clone());
            self.composer.current_draft.clone_from(&text);
            if let Some(qid) = active_qid {
                let answer = pq.drafts.entry(qid).or_default();
                if text.trim().is_empty() {
                    answer.ignored = Default::default();
                }
                answer.custom = text;
            }
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        self.composer.current_draft.clone_from(&text);
        self.slash_menu.forget_dismissal_unless_for(&text);
        if !self.state.list_view() {
            if self.composer.said_of.as_deref() != Some(text.as_str()) {
                self.composer.said_of = None;
                self.state.clear_error();
            }
            self.composer.sync_current_text(&self.state, &text);
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn update_intent(&mut self, intent: AgentIntent) -> Vec<AgentEffect> {
        if matches!(
            intent,
            AgentIntent::DraftChanged(_)
                | AgentIntent::DraftAt { .. }
                | AgentIntent::Enter
                | AgentIntent::PickerOpened
                | AgentIntent::Pick(_)
                | AgentIntent::Action(
                    ThreadAction::Open(_)
                        | ThreadAction::OpenDraft(_)
                        | ThreadAction::New
                        | ThreadAction::ProjectConversation(_)
                        | ThreadAction::OpenConversation { .. }
                        | ThreadAction::NewInProject(_)
                        | ThreadAction::SetDestination(_)
                        | ThreadAction::LauncherPrompt { .. }
                )
        ) {
            self.fetches.reading_history = false;
        }
        if !matches!(
            intent,
            AgentIntent::RememberPlace { .. }
                | AgentIntent::RememberList(_)
                | AgentIntent::ListShown
                | AgentIntent::TakeKeyboard
                | AgentIntent::ThreadCovered(_)
                | AgentIntent::DesktopSnapshot { .. }
                | AgentIntent::DisplaysChanged(_)
                | AgentIntent::AsksWaiting(_)
                | AgentIntent::RootState { .. }
                | AgentIntent::SharesState { stopped: false, .. }
                | AgentIntent::ShareTakeHighlight(_)
                | AgentIntent::HoverMenuRow(_)
        ) {
            self.fetches.cancel_start();
            self.in_hand.opening_request = None;
        }
        self.composer.keep_removed_quotes_in_front(&self.state);
        let mut effects = Vec::new();
        match intent {
            AgentIntent::RememberList(place) => {
                self.in_hand.history.list = place;
                return effects;
            }
            AgentIntent::ListShown => {
                if self.in_hand.history.settle(&mut self.project.saved) {
                    effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                }
                return effects;
            }
            AgentIntent::RememberPlace { thread, mut place } => {
                if self.state.thread() == Some(&thread) {
                    if self.state.current_turn() == Some(place.turn) {
                        place.height = 0;
                    }
                    self.in_hand.remember(thread, place);
                }
                return effects;
            }
            AgentIntent::ThreadCovered(covered) => self.in_hand.covered = covered,
            AgentIntent::DrawerOpened => {
                self.composer.invalidate_reviews(None, None, &mut effects);
                self.drawer_up = true;
                if self.in_hand.history.settle(&mut self.project.saved) {
                    effects.push(AgentEffect::SyncAgentView);
                }
                self.reset_ephemeral_drawer_ui();
                if !self.state.working() {
                    self.in_hand.child.check(&self.state, &mut effects);
                }
                let prev_mark = self.state.mark();
                if self.state.on_drawer_opened() {
                    effects.push(AgentEffect::LogMarkChange {
                        prev: prev_mark,
                        next: self.state.mark(),
                    });
                }
                let draft = self
                    .composer
                    .drafts
                    .get(&self.composer.active_key(&self.state))
                    .cloned()
                    .unwrap_or_default();
                self.composer.replace_draft(&draft);
                if !draft.is_empty() {
                    effects.push(AgentEffect::SetComposerText(draft));
                }
                self.sync_pending_question(&mut effects);
                if !self.state.turns().is_empty() && self.in_hand.place(&self.state).is_none_or(|place| place.at_bottom)
                {
                    effects.push(AgentEffect::ScrollToBottom);
                }
                effects.push(AgentEffect::Focus(self.drawer_focus()));
                if self.state.configured() {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
                }
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::SyncMarkOverlay);
                effects.push(AgentEffect::AgentKeyboard(true));
                effects.push(AgentEffect::RefreshWindows);
            }
            AgentIntent::DrawerClosed => {
                self.drawer_up = false;
                self.in_hand.covered = false;
                let prev_mark = self.state.mark();
                if self.state.on_drawer_closed() {
                    effects.push(AgentEffect::LogMarkChange {
                        prev: prev_mark,
                        next: self.state.mark(),
                    });
                }
                self.reset_ephemeral_drawer_ui();
                effects.push(AgentEffect::SyncMarkOverlay);
                effects.push(AgentEffect::AgentKeyboard(false));
                effects.push(AgentEffect::RefreshWindows);
            }
            AgentIntent::TakeKeyboard => {
                if self.in_hand.history.settle(&mut self.project.saved) {
                    effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                }
                effects.push(AgentEffect::Focus(self.drawer_focus()));
                if self.state.configured() {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
                }
                effects.push(AgentEffect::AgentKeyboard(true));
            }
            AgentIntent::AcceptSuggestion(text) => {
                if self.suggestion() == Some(text.as_str()) {
                    self.dismiss_suggestion();
                    self.set_composer_text(text, &mut effects);
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::DraftChanged(text) => self.edit_draft(Some(text.len()), text, &mut effects),
            AgentIntent::DraftAt { text, caret } => self.edit_draft(caret, text, &mut effects),
            AgentIntent::Paired(action) => {
                if let Some(action) = self.project.act_paired(
                    action,
                    |id| self.composer.draft_blocks_move(id, &self.state),
                    &mut effects,
                ) {
                    self.apply_action(action, &mut effects);
                }
            }
            AgentIntent::Linked(action) => {
                if let ProjectPanel::Inspect(id) = &self.project.panel
                    && (self.project.get(id).is_some() || matches!(action, super::LinkedAction::Back))
                {
                    let key = if matches!(action, super::LinkedAction::Send) {
                        self.composer.operation_key()
                    } else {
                        None
                    };
                    self.project.linked.act(id, action, key, &mut effects);
                }
            }
            AgentIntent::ProjectNameChanged(name) => self.project.name_changed(&mut self.state, name, &mut effects),
            AgentIntent::ProjectRemoteChanged(remote) => self.project.remote_changed(remote, &mut effects),
            AgentIntent::ProjectPlaceChanged(place) => {
                self.project.place_changed(&mut self.state, place, &mut effects);
            }
            AgentIntent::Enter => {
                self.enter(&mut effects);
            }
            AgentIntent::TakeMenuRow => {
                if let Some(menu) = self.menu() {
                    self.take(&menu, &mut effects);
                }
            }
            AgentIntent::ClickMenuRow(at) => {
                self.slash_menu.highlight = at;
                if let Some(menu) = self.menu() {
                    self.take(&menu, &mut effects);
                }
                if !effects
                    .iter()
                    .any(|e| matches!(e, AgentEffect::Focus(_) | AgentEffect::OpenSecretForm))
                {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            AgentIntent::HoverMenuRow(at) => {
                if self.slash_menu.highlight != at {
                    self.slash_menu.highlight = at;
                    self.slash_menu.navigated = self.menu().is_some_and(|menu| menu.inline.is_none());
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StepMenu(by) => {
                if let Some(menu) = self.menu().filter(super::Menu::takes_arrows) {
                    let rows = menu.items.len() as isize;
                    self.slash_menu.highlight = (self.slash_menu.highlight as isize + by).rem_euclid(rows) as usize;
                    self.slash_menu.navigated = true;
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StepProvider(by) => {
                if let Some(menu) = self.menu() {
                    let at = menu
                        .rail
                        .iter()
                        .position(|p| Some(&p.id) == menu.provider.as_ref())
                        .unwrap_or(0) as isize;
                    let rows = menu.rail.len() as isize;
                    if rows > 0 {
                        self.slash_menu.provider = Some(menu.rail[(at + by).rem_euclid(rows) as usize].id.clone());
                        self.reconcile_ui(&mut effects);
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::SelectProvider(provider) => {
                self.slash_menu.provider = Some(provider);
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Dismiss => {
                if self.folder_picker_open() {
                    self.apply_action(ThreadAction::WorkFolder(super::FolderAction::Close), &mut effects);
                } else if self.unfolded.header_menu {
                    self.unfolded.header_menu = false;
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.shares.share_menu_open() {
                    self.shares.close_share_menu();
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.in_hand.confirm_delete() {
                    self.apply_action(ThreadAction::CancelDelete, &mut effects);
                } else if self.confirming_repeat() {
                    self.apply_action(ThreadAction::CancelRepeat, &mut effects);
                } else if self.confirming_retry() {
                    self.apply_action(ThreadAction::CancelRetry, &mut effects);
                } else if self.confirm_promotion() {
                    self.apply_action(ThreadAction::CancelPromotion, &mut effects);
                } else if self.project_form_open() {
                    self.apply_action(ThreadAction::CancelMakeProject, &mut effects);
                } else if self.menu().is_some() {
                    if self.slash_menu.team_back() {
                        self.state.clear_error();
                        effects.push(AgentEffect::Focus(FocusTarget::Composer));
                    } else {
                        self.slash_menu.dismiss_for(self.composer.current_draft.clone());
                    }
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.unfolded.changes.as_ref().is_some_and(|view| view.undo.is_some()) {
                    self.apply_action(ThreadAction::UndoFiles(super::UndoAction::Cancel), &mut effects);
                } else if self.unfolded.changes.is_some() {
                    self.apply_action(ThreadAction::ChangeView, &mut effects);
                } else if self.unfolded.open_subagent.is_some() {
                    self.apply_action(ThreadAction::CloseSubagent, &mut effects);
                } else if self.unfolded.pending_subagent.take().is_some() {
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.suggestion().is_some() {
                    self.dismiss_suggestion();
                    effects.push(AgentEffect::NotifyDrawer);
                } else if let Some(parent) = self.state.beside_parent().map(str::to_owned) {
                    self.apply_action(ThreadAction::Open(parent), &mut effects);
                }
            }
            AgentIntent::CancelOpenRequest => {}
            AgentIntent::StopListed(thread) => {
                if self.drawer_up && self.state.can_stop_listed(&thread) {
                    self.stop_work(thread, None, &mut effects);
                }
            }
            AgentIntent::StopTurn => {
                self.stop_turn(&mut effects);
            }
            AgentIntent::WithdrawTask { parent, task } => {
                if self.drawer_up && self.state.connected() && self.state.configured() && !self.state.list_view() {
                    self.withdraw_task(parent, task, &mut effects);
                }
            }
            AgentIntent::GroupActivity { parent, group, action } => {
                if self.drawer_up && self.state.connected() && self.state.configured() && !self.state.list_view() {
                    self.group_activity(parent, group, action, &mut effects);
                }
            }
            AgentIntent::StopGroup { parent, group } => {
                if self.drawer_up && self.state.connected() && self.state.configured() && !self.state.list_view() {
                    self.stop_group(parent, group, &mut effects);
                }
            }
            AgentIntent::StopParent { child, parent } => {
                if self.composer.active_key(&self.state) == child
                    && let Some(record) = self.in_hand.child.parent(&self.state)
                    && record.thread() == Some(parent.as_str())
                    && self.state.can_stop_parent(&record)
                {
                    self.stop_work(parent, None, &mut effects);
                }
            }
            // Re-send stop even on `StopAllFromCompositor` so it queues behind any in-flight share-worker resume.
            AgentIntent::StopAllFromMark | AgentIntent::StopAllFromCompositor => {
                self.composer.clear_secret_values(None);
                if self.composer.waiting_for_save.take().is_some() {
                    self.cancel_before_send(
                        self.composer.pending_thread().map(str::to_owned),
                        "The Agent was stopped before sending. Send this message again to carry on.",
                        &mut effects,
                    );
                }
                if self.confirming_repeat() {
                    self.apply_action(ThreadAction::CancelRepeat, &mut effects);
                }
                self.in_hand.stop_all();
                self.sync_stopping(&mut effects);
                self.stop_all_hands(&mut effects);
            }
            AgentIntent::AnswerSecret { request, values } => {
                self.answer_secret(request, values, &mut effects);
            }
            AgentIntent::OpenSecretUrl(request) => {
                if let Some(ask) = self.pending_ask()
                    && ask.link.request == request
                    && let Some(url) = ask.private_request().and_then(|secret| secret.url.as_deref())
                    && crowbar_protocol::launcher::web_url_host(url).is_some()
                {
                    effects.push(AgentEffect::OpenUrl(url.to_owned()));
                }
            }
            AgentIntent::AnswerThread { request, chosen } => {
                self.answer_thread(request, chosen, &mut effects);
            }
            AgentIntent::TakeBackThread(request) => self.take_back_thread(request, &mut effects),
            AgentIntent::AnswerNote { request, note } => {
                if let Some(link) = self.answer_note(request, note.as_ref(), &mut effects) {
                    self.project.note_drafts.answered(&link, note.as_ref());
                }
            }
            AgentIntent::AnswerRequest { request, answer } => {
                self.answer_request(request, answer, &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::QuestionToggleOption {
                request,
                question_id,
                option_label,
            } => {
                self.question_toggle_option(request, question_id, option_label, &mut effects);
            }
            AgentIntent::QuestionAdvance { request } => {
                self.question_advance(request, &mut effects);
            }
            AgentIntent::QuestionPrevious { request } => {
                self.question_previous(request, &mut effects);
            }
            AgentIntent::AskToggleCollapsed => {
                if let Some(link) = self.asks.question_prompt(&self.state) {
                    self.asks.choose(Some(link.clone()));
                    self.sync_pending_question(&mut effects);
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else {
                    self.asks.toggle_collapsed(&self.state, &mut effects);
                }
            }
            AgentIntent::QuestionDismiss { request } => {
                self.answer_request(request, "no".into(), &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::AnswerShare { request, answer } => {
                self.shares.answer_share(&mut self.state, request, answer, &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::AnswerWaiting(place) => {
                self.answer_waiting(place, &mut effects);
            }
            AgentIntent::Action(ThreadAction::New) if !self.drawer_up && self.state.needs_first_run_card() => {
                self.state.select_thread(None);
            }
            AgentIntent::Action(ThreadAction::OpenRequest(_) | ThreadAction::OpenDecision(_)) if !self.drawer_up => {}
            AgentIntent::Action(ThreadAction::DismissLaunch(key)) => {
                if !self.state.is_busy() {
                    self.unfolded.header_menu = false;
                    if let Some(recovery) = self.in_hand.launch.dismiss(&key, &mut effects) {
                        self.recover_launch(recovery, &mut effects);
                        self.reconcile_ui(&mut effects);
                    } else {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::Action(
                ThreadAction::AskRetry(turn)
                | ThreadAction::RetryTurn { turn, .. }
                | ThreadAction::RetryChoice(turn, _)
                | ThreadAction::ConfirmRetryMove(turn),
            ) if !self.render_snapshot().can_retry(turn) => {}
            AgentIntent::Action(ThreadAction::StopWaitingTurn) => {
                self.unfolded.header_menu = false;
                if self.state.configured()
                    && let Some(thread) = self.state.thread().map(str::to_string)
                    && let Some(turn) = self.state.current_turn()
                {
                    self.stop_work(thread, Some(turn), &mut effects);
                }
            }
            AgentIntent::Action(action) => {
                let send = matches!(action, ThreadAction::LauncherPrompt { send: true, .. });
                if self.apply_action(action, &mut effects)
                    && send
                    && self.drawer_up
                    && !self.state.needs_first_run_card()
                    && self.state.can_send()
                {
                    self.send(&mut effects);
                }
            }
            #[cfg(any(test, feature = "gallery"))]
            AgentIntent::SharesChanged(allowances) => {
                let active_uses = self.state.active_uses().to_vec();
                let active_streams = self.state.active_streams().to_vec();
                let stopped = self.state.hands_stopped();
                self.apply_shares_state(allowances, active_uses, active_streams, stopped, &mut effects);
            }
            AgentIntent::SharesState {
                allowances,
                active_uses,
                active_streams,
                stopped,
            } => {
                self.apply_shares_state(allowances, active_uses, active_streams, stopped, &mut effects);
            }
            AgentIntent::AsksWaiting(threads) => {
                self.forget_told_titles();
                let changed = self.state.set_ask_threads(threads);
                self.tell_thread_titles(None, &mut effects);
                if changed {
                    self.project.check_goals(&self.state, true, &mut effects);
                    self.in_hand.live_revision += 1;
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::RootState {
                yolo,
                until,
                allowances,
            } => {
                if self.state.set_root_state(yolo, until, allowances) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::AskYoloMode(duration) => {
                effects.push(AgentEffect::Root(RootOp::AskYoloMode(duration)));
            }
            AgentIntent::YoloModeOff => {
                effects.push(AgentEffect::Root(RootOp::YoloModeOff));
            }
            AgentIntent::SwitchRootAllowance(on) => {
                if (!on || self.state.connected() && self.state.thread_options_available())
                    && let Some(thread) = self.state.thread().map(str::to_string)
                {
                    if on {
                        self.tell_thread_titles(Some(&thread), &mut effects);
                    }
                    effects.push(AgentEffect::Root(if on {
                        RootOp::AskRootAllowance(thread)
                    } else {
                        RootOp::EndRootAllowance(thread)
                    }));
                }
            }
            AgentIntent::RootAskFailed(message) => {
                self.state.show_error(message);
                if self.drawer_up {
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ShareTakeHighlight(highlight) => {
                if self.state.set_take_highlight(highlight) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                }
            }
            AgentIntent::DesktopSnapshot { snapshot, displays } => {
                let changed = self.apply_desktop_snapshot(snapshot, displays);
                if changed && self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::DisplaysChanged(displays) => {
                let changed = self.apply_authoritative_displays(displays);
                if changed && self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ShareGrantFailed {
                thread,
                request,
                kind,
                target,
                message,
            } => {
                let sending = thread
                    .as_deref()
                    .filter(|id| request.is_none() && self.shares.sends_with(id));
                if let Some(thread) = sending {
                    self.state.end_sending(Some(thread));
                    self.composer.forget_submission(Some(thread));
                }
                let pending_grant_failed = self.shares.grant_failed(
                    &self.state,
                    thread.as_deref(),
                    request.as_deref(),
                    kind,
                    target.as_deref(),
                    &mut effects,
                );
                if pending_grant_failed {
                    self.state.end_sending(None);
                    self.state.share_grant_failed(None, message);
                    self.composer.request_receipt(&self.state, &mut effects);
                } else if let Some(thread) = thread.as_deref().filter(|id| Some(*id) != self.state.thread()) {
                    let title = self.thread_title(thread);
                    self.state.show_error(if title.is_empty() {
                        format!("An earlier Share failed. {message}")
                    } else {
                        format!("Share failed in “{title}” — {message}")
                    });
                } else if request.is_none() && self.composer.pending_key().is_some() {
                    self.state.show_error(message);
                } else {
                    self.state.share_grant_failed(request.as_deref(), message);
                    if request.is_none() {
                        self.refresh_after_refusal(&mut effects);
                    }
                }
                if self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::SendNotSent {
                thread,
                draft_key,
                message,
            } => {
                let ours = match &thread {
                    Some(thread) => self.state.sends_from(Some(thread)),
                    None => draft_key.as_deref() == self.composer.pending_key(),
                };
                if !ours {
                    return effects;
                }
                // Keep `hands_stopped` true so the retry resumes Fulcrum before sending.
                self.state.mark_hands_stopped();
                self.cancel_before_send(thread, &message, &mut effects);
            }
            AgentIntent::AddQuote(input) => {
                if !self.add_quote(*input, &mut effects) {
                    return effects;
                }
            }
            AgentIntent::UpdateQuote { ref comment, .. }
            | AgentIntent::RemoveQuote {
                comment: Some(ref comment),
                ..
            } if self.check_public_text(comment).is_err() => {
                self.refuse("Keep the secret value out of the comment.".into(), &mut effects);
            }
            AgentIntent::UpdateQuote { id, comment } => {
                if self.composer.update_quote(&self.state, id, comment).is_some() {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::RemoveQuoteImage { quote_id, image_id } => {
                if self.composer.remove_quote_image(&self.state, quote_id, image_id) {
                    let has_quotes = self.composer.has_current_quotes(&self.state);
                    self.asks
                        .sync_composer_placeholder(&self.state, has_quotes, &mut effects);
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::RemoveQuote { id, comment } => {
                if self.composer.remove_quote(&self.state, id, comment) {
                    let has_quotes = self.composer.has_current_quotes(&self.state);
                    self.asks
                        .sync_composer_placeholder(&self.state, has_quotes, &mut effects);
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ClearQuotes => {
                if self.composer.clear_quotes(&self.state) {
                    self.asks.sync_composer_placeholder(&self.state, false, &mut effects);
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::RestoreQuotes => {
                if self.composer.restore_removed_quotes(&self.state) {
                    self.state.clear_error();
                    self.asks.sync_composer_placeholder(&self.state, true, &mut effects);
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ForgetRemovedQuotes => {
                if self.composer.forget_removed_quotes() {
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::TextInputFailed(notice) => {
                if let Some(question) = &mut self.asks.pending_question {
                    question.input_notice = Some(notice);
                } else {
                    self.composer.notices.text = Some(notice);
                }
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::StageAttachments {
                target_key,
                images,
                documents,
                notice,
            } => {
                if self
                    .composer
                    .stage_attachments(&self.state, &target_key, images, documents, notice)
                {
                    self.state.clear_error();
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::StageSecrets(values) => match self.check_secrets(&values) {
                Ok(()) => {
                    self.composer.stage_secrets(&self.state, values);
                    self.state.clear_error();
                    effects.extend([
                        AgentEffect::SyncAgentView,
                        AgentEffect::RefreshWindows,
                        AgentEffect::NotifyDrawer,
                    ]);
                }
                Err(message) => self.refuse(message.into(), &mut effects),
            },
            AgentIntent::RemoveStagedSecret(id) => {
                if self.composer.remove_secret(&self.state, id) {
                    self.state.clear_error();
                    effects.extend([
                        AgentEffect::SyncAgentView,
                        AgentEffect::RefreshWindows,
                        AgentEffect::NotifyDrawer,
                    ]);
                }
            }
            AgentIntent::RemoveStagedImage(id) => {
                if self.composer.remove_staged_image(&self.state, id) {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::RemoveStagedDocument(id) => {
                if self.composer.remove_staged_document(&self.state, id) {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::RemoveStagedDelegate => {
                if self.composer.remove_staged_delegate(&self.state) {
                    self.state.clear_error();
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::RemoveStagedGoal => {
                if let Some(thread) = self.state.thread()
                    && self.composer.goals.remove(thread).is_some()
                {
                    self.state.clear_error();
                    effects.extend([
                        AgentEffect::SyncAgentView,
                        AgentEffect::RefreshWindows,
                        AgentEffect::NotifyDrawer,
                    ]);
                }
            }
            AgentIntent::ClearAttachments => {
                if self.composer.clear_attachments(&self.state) {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::RefreshWindows);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::DismissAttachmentNotice => {
                if self.composer.notices.dismiss() {
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::OpenDocument(path) => {
                if !path.is_empty() {
                    effects.push(AgentEffect::OpenFile(path));
                }
            }
            AgentIntent::ModelPickerFreeModels { instance, enabled } => {
                self.pick(
                    crate::agent::slash::Run::SetFreeModels { instance, enabled },
                    &mut effects,
                );
            }
            AgentIntent::VisitHistory { link, source } => {
                if self.drawer_up
                    && self.can_open_from_launcher()
                    && self.state.connected()
                    && link.thread == source.thread
                    && self.state.threads().iter().any(|row| link.matches(row))
                {
                    self.fetches.reading_history = true;
                    self.visit_history(link, &source, &mut effects);
                    effects.extend(self.update_event(AgentEvent::Resumed(*source)));
                }
            }
            AgentIntent::ReturnHistory(source) => {
                if self.drawer_up && self.can_open_from_launcher() {
                    self.fetches.reading_history = true;
                    self.return_history(source, &mut effects);
                }
            }
            AgentIntent::MenuOpened => {
                self.unfolded.header_menu = false;
                self.shares.close_share_menu();
                effects.push(AgentEffect::SyncAgentView);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::PickerOpened => {
                self.fetches.picker_opened();
                self.shares.close_share_menu();
                if std::mem::take(&mut self.unfolded.header_menu) {
                    effects.push(AgentEffect::SyncAgentView);
                }
                self.fetches.ask_for_picker(&mut self.state, &mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::PickerClosed => {
                if self.picking_retry().is_some() {
                    self.unfolded.retry = None;
                }
                self.fetches.picker_closed(&self.state);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Pick(run) => {
                self.pick(run, &mut effects);
                effects.push(AgentEffect::SyncAgentView);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::FolderLaunchResult(request, result) => {
                if self.project.folder_opened(request, result) {
                    if self.project.error.is_some() {
                        effects.push(AgentEffect::AgentKeyboard(true));
                    } else {
                        self.project.close();
                        effects.push(AgentEffect::SyncAgentView);
                    }
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::SignInLaunchResult(result) => {
                if let Err(error) = result {
                    self.state.sign_in_launch_failed(error);
                    effects.push(AgentEffect::SyncAgentView);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
        }
        self.mark_visible_thread_seen(&mut effects);
        effects
    }

    fn add_quote(&mut self, input: super::types::QuoteInput, effects: &mut Vec<AgentEffect>) -> bool {
        let super::types::QuoteInput {
            at,
            preview,
            markdown,
            is_code,
            code_language,
            comment,
            source,
            images,
        } = input;
        let (target, chosen) = match at {
            super::types::QuoteAt::Current => (self.composer.quote_target_in_view(&self.state), false),
            super::types::QuoteAt::Chosen(mut target) => {
                if let QuoteTarget::Conversation { project, thread } = &target {
                    let row = project.conversation(self.state.threads());
                    if row.is_some_and(|row| row.archived) || row.map(|row| &row.thread) != thread.as_ref() {
                        return false;
                    }
                }
                if let QuoteTarget::NewInProject(project) | QuoteTarget::Conversation { project, .. } = &mut target {
                    let Some(current) = self.project.destination(project) else {
                        return false;
                    };
                    project.start.clone_from(&current.start);
                    if project.as_ref() != current {
                        return false;
                    }
                }
                (Some(target), true)
            }
        };
        if !images.is_empty() && !self.takes_pictures(target.as_ref()) {
            return false;
        }
        let target = target.unwrap_or_else(|| self.composer.new_draft_in_view());
        let key = match self.composer.add_quote_to_target(
            &self.state,
            super::types::NewStagedQuote {
                target,
                preview,
                markdown,
                is_code,
                code_language,
                comment,
                source,
                images,
                set_sticky: chosen,
            },
        ) {
            Ok(key) => key,
            Err(message) => {
                self.refuse(message.into(), effects);
                return false;
            }
        };
        if !chosen {
            self.state.clear_error();
        }
        self.show_quoted_draft(&key, effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::RefreshWindows);
        if !chosen || self.drawer_up {
            effects.push(AgentEffect::NotifyDrawer);
        }
        true
    }

    fn forget_ended_thread(&mut self, thread: &str, deleted: bool, effects: &mut Vec<AgentEffect>) {
        if self.in_hand.conversation_for(thread).is_some() {
            self.in_hand.conversation = None;
        }
        self.in_hand.history.last.retain(|_, row| row.thread() != Some(thread));
        if self
            .in_hand
            .history
            .selected
            .as_ref()
            .and_then(super::Selection::thread)
            == Some(thread)
        {
            self.in_hand.history.selected = None;
        }
        self.forget_quote_window(thread);
        self.composer.forget_quote(thread);
        self.asks.forget_thread(thread);
        self.project.note_drafts.thread_ended(thread);
        if deleted {
            self.in_hand.forget_place(thread);
            self.composer.drafts.remove(thread);
            self.composer.ignored.remove(thread);
            self.composer.rechecks.remove(thread);
            self.composer.quotes.remove(thread);
            self.composer.attached_images.remove(thread);
            self.composer.attached_documents.remove(thread);
            self.composer.take_secret_labels(thread);
            self.composer.delegates.remove(thread);
            self.composer.goals.remove(thread);
        }
        if self.composer.sticky_quote_target.as_deref() == Some(thread) {
            self.composer.sticky_quote_target = None;
        }
        self.shares.forget_ended_thread(thread, effects);
    }
}
