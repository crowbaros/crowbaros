// SPDX-License-Identifier: MIT
//! In-process Model-View-Update (MVU) reducer for the Agent's surface.
//!
//! Consolidates `AgentState`, per-thread drafts, submitted-message
//! reconciliation, the "Make this a project" form, slash-menu highlight and
//! fetch guards, `catalog_epoch` invalidation, onboarding focus transitions,
//! and Mark transitions behind a pure `handle_intent` / `handle_event` ->
//! `Vec<AgentEffect>` seam. `AgentSurface::render` performs zero Lever IPC and
//! zero `Model`/entity mutations during paint, and the Agent UX is
//! unit-testable in-process without GPUI.

mod actions;
mod asks;
pub(crate) mod child;
mod composer;
mod desktop;
mod fetches;
mod forks;
mod fulcrum;
mod handle;
mod launch;
mod organization;
mod project;
mod questions;
mod quote_targets;
mod reconcile;
mod send;
mod shares;
mod slash_menu;
mod snapshot;
mod subagents;
mod threads_in_hand;
mod types;
mod undo_files;
mod unfolded;

use asks::{Asks, PendingQuestionState, QueuedAsk};
pub(crate) use composer::compose_message_with_quotes;
#[cfg(test)]
pub(crate) use composer::reconcile_draft_on_sent;
pub(crate) use composer::work_folders::{FolderPicker, StartsIn, WorkPlace, left_out};
use composer::{Composer, collect_send_documents, collect_send_images, draft_key};
use desktop::Desktop;
use fetches::CatalogFetches;
pub(crate) use fetches::GuidanceRead;
#[cfg(test)]
pub(crate) use fetches::should_reset_offer_on_menu_close;
pub(crate) use launch::LaunchNotice;
use organization::Undo;
pub(crate) use project::{CloneStep, ProjectFormState, ProjectPanel, display_folder_path, validate_project_form};
pub(crate) use project::{GoalEdit, GoalsPanel, PairedForm, PairedStep, goal_conversation, goal_message};
pub(crate) use project::{LinkedPage, LinkedView, OwnerList, PairedPage, PairedView, PeerThreads};
pub(crate) use project::{NoteDrafts, NoteEdit, NotesPanel, notes_project};
#[cfg(test)]
pub(crate) use project::{browse_start_path, join_project_place};
use shares::Shares;
use slash_menu::SlashMenu;
#[cfg(test)]
pub(crate) use slash_menu::list_for_key;
pub(crate) use snapshot::AgentRenderSnapshot;
use threads_in_hand::{Origin, ThreadsInHand, Visit};
pub(crate) use types::NoteAction;
pub(crate) use types::*;
use unfolded::Unfolded;
pub(crate) use unfolded::{ChangeRead, OpenChanges, UndoView};

use std::collections::BTreeMap;

use super::state::AgentState;
use crate::agent::slash::Menu;
use crowbar_protocol::lever::{RequestLink, RequestQuestion};

pub(crate) struct NotReady {
    pub(crate) why: String,
    pub(crate) instead: Option<&'static str>,
}

pub(crate) struct PendingIntake {
    target: std::sync::Arc<str>,
    question: Option<(RequestLink, RequestQuestion)>,
}

/// Deep in-process MVU controller owning all Agent domain and drawer UI state.
#[derive(Debug)]
pub(crate) struct AgentController {
    state: AgentState,
    drawer_up: bool,
    project: ProjectFormState,
    asks: Asks,
    composer: Composer,
    desktop: Desktop,
    shares: Shares,
    fetches: CatalogFetches,
    in_hand: ThreadsInHand,
    slash_menu: SlashMenu,
    unfolded: Unfolded,
    /// The person stopped the Agent's hands and Fulcrum has not yet reported
    /// `stopped: true`, so an earlier `stopped: false` still in flight must
    /// not clear the stop.
    stop_unconfirmed: bool,
    was_choosing: bool,
    /// The title Fulcrum was last told of each thread its asks name.
    told_titles: std::collections::HashMap<String, String>,
}

impl AgentController {
    pub(crate) fn new(configured: bool) -> Self {
        let state = AgentState::new(configured);
        let seen_catalog_epoch = state.catalog_epoch();
        let was_choosing = state.needs_first_run_card();
        Self {
            state,
            drawer_up: false,
            project: ProjectFormState::default(),
            asks: Asks::new(),
            composer: Composer::new(),
            desktop: Desktop::new(),
            shares: Shares::new(),
            fetches: CatalogFetches::new(seen_catalog_epoch),
            in_hand: ThreadsInHand::new(),
            slash_menu: SlashMenu::new(),
            unfolded: Unfolded::new(),
            stop_unconfirmed: false,
            was_choosing,
            told_titles: std::collections::HashMap::new(),
        }
    }

    pub(crate) fn restore(drafts: DraftArchive, seed: u128) -> Self {
        let mut controller = Self::new(true);
        controller.in_hand.history.clone_from(&drafts.history);
        if !drafts.listed
            && drafts.active.is_none()
            && let Some(Selection::Conversation { thread, project }) = &drafts.history.selected
        {
            controller.fetches.reading_history = true;
            controller.in_hand.conversation = Some((thread.clone(), project.clone()));
        }
        if let Some(active) = drafts
            .active
            .as_ref()
            .and_then(|id| drafts.drafts.iter().find(|d| d.id == *id))
        {
            controller.state.select_thread(None);
            controller.composer.restore_selection(&mut controller.state, active);
        } else if drafts.listed {
            controller.state.choose_destination(None);
            controller.state.enter_list_view();
        }
        controller.project.linked.drafts.clone_from(&drafts.linked);
        controller.project.linked.drafts.retain(LinkedDraft::has_content);
        controller.composer.restore(drafts, seed);
        controller
    }

    pub(crate) fn elapsed_time_running(&self) -> bool {
        self.state.elapsed_time_running()
            || self
                .in_hand
                .child
                .parent(&self.state)
                .is_some_and(|p| p.elapsed_time_running())
    }

    pub(crate) fn state(&self) -> &AgentState {
        &self.state
    }

    #[cfg(test)]
    pub(crate) fn draft_for(&self, key: &str) -> Option<&str> {
        self.composer.drafts.get(key).map(String::as_str)
    }

    pub(crate) fn opening_request(&self) -> bool {
        self.in_hand.opening_request.is_some()
    }

    pub(crate) fn mark_revision(&self) -> u64 {
        if self.state.mark() == super::Mark::Done {
            self.in_hand.result_revision
        } else {
            self.in_hand.live_revision
        }
    }

    pub(crate) fn marked_threads(&self) -> impl Iterator<Item = &crate::agent::types::ThreadSummary> {
        self.in_hand.marked_threads(&self.state)
    }

    pub(crate) fn has_marked_threads(&self) -> bool {
        self.state.connected()
            && (self.in_hand.has_marked_threads(self.state.mark()) || self.state.has_held_decisions())
    }

    pub(crate) fn stopping_threads(&self) -> &std::collections::HashSet<String> {
        &self.in_hand.stopping
    }

    pub(crate) fn stopping(&self) -> bool {
        self.in_hand.all_stopping()
            && !self.state.has_held_decisions()
            && matches!(self.state.mark(), super::Mark::Waiting | super::Mark::Working)
            && self.state.ask_threads().is_empty()
            && !self.state.any_window_in_use()
            && !self.state.any_capture_stream_active()
    }

    pub(crate) fn finished_away(&self) -> impl Iterator<Item = &crate::agent::types::ThreadSummary> {
        self.in_hand.finished_away(&self.state)
    }

    pub(crate) fn list_place(&self) -> &ListPlace {
        &self.in_hand.history.list
    }

    pub(crate) fn focused_project(&self) -> Option<&str> {
        self.in_hand.history.focused.as_deref()
    }

    pub(crate) fn new_thread_action(&self) -> ThreadAction {
        self.focused_project()
            .map_or(ThreadAction::New, |id| ThreadAction::NewInProject(id.to_owned()))
    }

    pub(crate) fn selected_project(&self) -> Option<&str> {
        let id = if self.state.list_view() {
            match self.in_hand.history.selected.as_ref()? {
                Selection::Thread(id) | Selection::Conversation { thread: id, .. } => id.as_str(),
                Selection::Draft(id) => {
                    return self
                        .composer
                        .unsent_threads
                        .iter()
                        .find(|draft| draft.id == *id)?
                        .project
                        .as_ref()
                        .map(|p| p.id.as_str());
                }
            }
        } else if let Some(id) = self.state.thread() {
            id
        } else {
            return self.state.draft_project().map(|p| p.id.as_str());
        };
        self.state
            .threads()
            .iter()
            .find(|t| t.thread == id && !t.archived)
            .and_then(|t| t.project.as_deref())
    }

    pub(crate) fn visiting_activity(&self) -> bool {
        self.in_hand.before_visit.is_some()
    }

    pub(crate) fn visiting_history(&self) -> bool {
        matches!(self.in_hand.before_visit, Some(Visit::Search { .. }))
    }

    pub(crate) fn visiting_goal(&self) -> bool {
        let mut visit = self.in_hand.before_visit.as_ref();
        while let Some(Visit::Search { previous, .. }) = visit {
            visit = previous.as_deref();
        }
        matches!(visit, Some(Visit::Goals { .. }))
    }

    pub(crate) fn history_behind_goals(&self) -> bool {
        let mut visit = self.in_hand.before_visit.as_ref();
        while let Some(Visit::Goals { previous, .. }) = visit {
            visit = previous.as_deref();
            if matches!(visit, Some(Visit::Search { .. })) {
                return true;
            }
        }
        false
    }

    pub(crate) fn manual_order(&self) -> bool {
        self.in_hand.history.manual()
    }

    pub(crate) fn project(&self) -> &ProjectFormState {
        &self.project
    }

    pub(crate) fn confirm_delete(&self) -> bool {
        self.in_hand.confirm_delete()
    }

    pub(crate) fn confirming_repeat(&self) -> bool {
        self.in_hand.child.repeat.is_some()
    }

    pub(crate) fn confirm_promotion(&self) -> bool {
        self.in_hand.child.confirming_promotion(&self.state)
    }

    /// Whether a composer Share popover is currently open.
    pub(crate) fn share_menu_open(&self) -> bool {
        self.shares.share_menu_open()
    }

    /// Current structured Q&A ask snapshot without cloning full `AgentState`.
    pub(crate) fn pending_question(&self) -> Option<PendingQuestionSnapshot> {
        let mut question = self.asks.pending_question_snapshot(&self.state)?;
        if self.inserting_text() {
            question.can_advance = false;
            question.is_complete = false;
        }
        Some(question)
    }

    /// Current head of the unified docked-ask queue without cloning full `AgentState`.
    pub(crate) fn pending_ask(&self) -> Option<PendingAskSnapshot> {
        self.current_ask(self.pending_question().as_ref())
    }

    fn current_ask(&self, question: Option<&PendingQuestionSnapshot>) -> Option<PendingAskSnapshot> {
        if self.state.stopping(self.stopping_threads()) {
            return None;
        }
        self.asks.pending_ask_snapshot(&self.state, question)
    }

    pub(crate) fn current_draft(&self) -> &str {
        &self.composer.current_draft
    }

    pub(crate) fn draft_caret(&self) -> Option<usize> {
        self.composer.caret
    }

    pub(crate) fn current_draft_key(&self) -> String {
        self.composer.active_key(&self.state)
    }

    pub(crate) fn staged_secrets(&self) -> Vec<StagedSecret> {
        self.composer.secrets.current(&self.current_draft_key())
    }

    pub(crate) fn spelling_scope(&mut self) -> crowbar_spelling::IgnoredWords {
        if let Some((turn, request, _)) = self.asks.structured_question(&self.state)
            && let Some(pending) = &mut self.asks.pending_question
            && pending.link.turn == turn
            && pending.link.request == request.id
            && let Some(question) = request.questions.get(pending.question_index)
        {
            return pending.drafts.entry(question.id.clone()).or_default().ignored.clone();
        }
        let key = self.composer.active_key(&self.state);
        if !self.composer.ignored.contains_key(&key) {
            self.composer
                .ignored
                .retain(|id, _| self.composer.drafts.contains_key(id));
        }
        self.composer.ignored.entry(key).or_default().clone()
    }

    pub(crate) fn recovery_destination(&self) -> Option<ThreadAction> {
        if !matches!(self.project.panel, ProjectPanel::Destination { new_thread: false }) {
            return None;
        }
        let draft = self.state.draft_project()?;
        if self.project.destination(draft).is_some() {
            return None;
        }
        let saved = self.project.get(&draft.id);
        Some(ThreadAction::SetDestination(saved.map(|project| project.id.clone())))
    }

    fn can_change_destination(&self) -> bool {
        self.state.thread().is_none()
            && !self.state.in_side()
            && !self.state.list_view()
            && !self.state.is_busy()
            && !self.state.sending()
            && !self.project.saving
            && self
                .composer
                .pending_owner()
                .is_none_or(|owner| self.composer.active_unsent.as_deref() != Some(owner))
    }

    pub(crate) fn can_open_desktop_target(&self) -> bool {
        self.state.may_leave()
            && !self.project.saving
            && !self.project.opening_folder
            && !matches!(self.project.panel, ProjectPanel::Clone(_))
    }

    pub(crate) fn can_open_from_launcher(&self) -> bool {
        self.can_open_desktop_target()
            && !self.confirm_delete()
            && !self.confirm_promotion()
            && matches!(self.project.panel, ProjectPanel::Closed | ProjectPanel::Inspect(_))
    }

    pub(crate) fn refuses_prompt(&self, send: bool) -> Option<&'static str> {
        if !self.can_open_from_launcher() {
            Some("Finish the current action in the Agent’s surface first.")
        } else if send && self.first_message_waits() {
            Some("Your last message is still being sent. Try again in a moment.")
        } else {
            None
        }
    }

    pub(crate) fn not_ready(&self) -> Option<NotReady> {
        const DRAFT: &str = "Open a draft in the Agent’s surface";
        let not_ready = |why: &str, instead| {
            Some(NotReady {
                why: why.into(),
                instead,
            })
        };
        if !self.state.connected() {
            not_ready("Lever is offline", Some(DRAFT))
        } else if let Some(problem) = self.state.harness_settings_error() {
            not_ready(problem, Some("Open Lever Settings for details"))
        } else if self.state.no_harness() {
            not_ready("No harness is on", Some("Open the Agent’s surface for setup"))
        } else if self.state.sign_in_unknown() {
            not_ready(
                "Lever couldn’t check sign-in. Choose Check harnesses in Lever Settings",
                None,
            )
        } else if self.state.new_thread_needs_setup() {
            not_ready(
                self.state
                    .setup_progress()
                    .unwrap_or("Finish Model setup in Lever Settings to send"),
                None,
            )
        } else {
            let unusable = self.state.new_thread_instance_unusable()?;
            not_ready(&unusable.chip_label(), Some(DRAFT))
        }
    }

    pub(crate) fn first_message_waits(&self) -> bool {
        self.state.sends_from(None) || self.composer.pending_key().is_some()
    }

    pub(crate) fn can_open_project_panel(&self) -> bool {
        self.state.connected()
            && !self.state.is_busy()
            && !self.project.saving
            && !self.project.opening_folder
            && !self.confirm_delete()
            && !self.confirm_promotion()
            && self.state.task_parent().is_none()
            && !self.state.in_side()
    }

    pub(crate) fn project_form_open(&self) -> bool {
        self.project.is_open()
    }

    pub(crate) fn current_clipboard_share(&self) -> ClipboardShareMode {
        self.shares.current_clipboard_share(&self.state)
    }

    pub(crate) fn current_visual_share(&self) -> VisualShareMode {
        self.shares.current_visual_share(&self.state)
    }

    pub(crate) fn active_visual_allowances(&self) -> Vec<VisualShareTarget> {
        self.shares.active_visual_allowances(&self.state)
    }

    pub(crate) fn current_use_share(&self) -> VisualShareMode {
        self.shares.current_use_share(&self.state)
    }

    pub(crate) fn track_quote(&mut self) -> std::sync::Arc<str> {
        self.composer.track_quote(&self.state)
    }

    pub(crate) fn tracks_quote(&self, target: &std::sync::Arc<str>) -> bool {
        self.composer.tracks_quote(target)
    }

    pub(crate) fn matches_draft_target(&self, target_key: &str) -> bool {
        self.composer.matches_draft_target(&self.state, target_key)
    }

    pub(crate) fn track_intake(&mut self, target_key: &str, source: DraftIntake) -> PendingIntake {
        if matches!(source, DraftIntake::PasteText | DraftIntake::Reference)
            && self.matches_draft_target(target_key)
            && !self.inserting_text()
        {
            self.clear_input_notice();
        }
        PendingIntake {
            target: self.composer.track_intake(target_key, source),
            question: self.input_question(),
        }
    }

    fn clear_input_notice(&mut self) {
        if let Some(question) = &mut self.asks.pending_question {
            question.input_notice = None;
        } else {
            self.composer.notices.text = None;
        }
    }

    fn inserting_text(&self) -> bool {
        self.composer.current_intake(&self.state).any(|source| {
            matches!(
                source,
                DraftIntake::PasteText | DraftIntake::Reference | DraftIntake::PrivatePaste | DraftIntake::SecretForm
            )
        })
    }

    fn input_question(&self) -> Option<(RequestLink, RequestQuestion)> {
        let pending = self.asks.pending_question.as_ref()?;
        let (_, request, _) = self.asks.structured_question(&self.state)?;
        Some((
            pending.link.clone(),
            request.questions.get(pending.question_index)?.clone(),
        ))
    }

    pub(crate) fn accepts_files(&self) -> bool {
        self.asks.pending_question.is_none() && self.state.thread_options_available()
    }

    pub(crate) fn file_picker_open(&self) -> bool {
        self.composer
            .file_picker
            .as_ref()
            .is_some_and(|file| file.strong_count() > 0)
    }

    pub(crate) fn file_picker_closed(&mut self) {
        self.composer.file_picker = None;
    }

    pub(crate) fn file_picker_busy(&self) -> bool {
        self.composer.file_picker_busy()
    }

    /// Active attachment key (thread ID or unsent draft ID) and intake context snapshot
    /// for clipboard paste / file-picker workers.
    pub(crate) fn attachment_intake_context(&mut self) -> (String, IntakeContext) {
        if self.state.thread().is_none() && self.composer.active_unsent.is_none() {
            self.composer.active_unsent = Some(self.composer.allocate_unsent());
        }
        let key = self.composer.active_key(&self.state);
        let quotes = self.composer.current_quotes(&self.state);
        let draft_images = self.composer.current_images(&self.state);
        let draft_docs = self.composer.current_documents(&self.state);
        let existing_image_count = self.composer.current_image_count(&self.state);
        let existing_image_paths = draft_images.iter().filter_map(|img| img.source_path.clone()).collect();
        let existing_document_paths = draft_docs.iter().map(|doc| doc.canonical_path.clone()).collect();
        let mut existing_image_labels: Vec<String> = quotes
            .iter()
            .flat_map(|q| q.images.iter())
            .filter_map(|img| img.label.clone())
            .collect();
        existing_image_labels.extend(draft_images.iter().filter_map(|img| img.label.clone()));
        (
            key,
            IntakeContext {
                existing_image_count,
                existing_document_count: draft_docs.len(),
                existing_image_paths,
                existing_document_paths,
                existing_image_labels,
            },
        )
    }

    /// Total staged quotes across all threads and unsent drafts (shown on the top-bar robot icon).
    pub(crate) fn total_staged_quotes(&self) -> usize {
        self.composer.total_staged_quotes()
    }

    /// Key of the thread or unsent draft that should open when clicking the top-bar quote indicator.
    pub(crate) fn primary_quoted_target(&self) -> Option<String> {
        self.composer.primary_quoted_target(&self.state)
    }

    /// Last target key (`thread_id` or `draft:...`) chosen in the global Quote popover.
    pub(crate) fn sticky_quote_target(&self) -> Option<&str> {
        self.composer.sticky_quote_target.as_deref()
    }

    /// Number of staged quotes currently held for a specific thread or draft key.
    pub(crate) fn staged_quotes_for_key(&self, key: &str) -> usize {
        self.composer.staged_quotes_for_key(key)
    }

    fn in_project_conversation(&self) -> bool {
        self.in_hand.conversation.is_some() || self.composer.in_conversation_draft()
    }

    fn matches_conversation(&self, id: &str, thread: &str) -> bool {
        self.project
            .get(id)
            .and_then(|project| project.conversation(self.state.threads()))
            .is_some_and(|row| !row.archived && row.thread == thread)
    }

    pub(crate) fn staged_conversation(&self, thread: &str) -> Option<&str> {
        self.composer
            .quotes
            .get(thread)?
            .iter()
            .find_map(|quote| quote.conversation.as_deref())
    }

    fn quote_thread(&self, thread: &str) -> (QuoteTarget, String) {
        let guard = self.in_hand.conversation_for(thread);
        if let Some(id) = guard.as_deref().or_else(|| self.staged_conversation(thread)) {
            let Some(project) = self.project.get(id).filter(|_| self.matches_conversation(id, thread)) else {
                return (QuoteTarget::NewThread, "New thread".into());
            };
            return (
                QuoteTarget::conversation(project, Some(thread.into())),
                format!("Project conversation in {}", project.name),
            );
        }
        (QuoteTarget::Thread(thread.into()), self.target_label(thread))
    }

    /// Default target `(QuoteTarget, display_label)` when opening the global Quote popover.
    pub(crate) fn default_global_quote_target(&self) -> (QuoteTarget, String) {
        if let Some(sticky) = self.composer.sticky_quote_target.as_deref() {
            if self.visible_drafts().any(|d| d.id == sticky) {
                return (QuoteTarget::Draft(sticky.to_string()), self.target_label(sticky));
            }
            if self.state.threads().iter().any(|t| t.thread == sticky) || self.state.thread() == Some(sticky) {
                return self.quote_thread(sticky);
            }
        }
        if let Some(tid) = self.state.thread() {
            return self.quote_thread(tid);
        }
        if let Some(did) = self.composer.active_unsent.as_deref() {
            if let Some(draft) = self.composer.unsent_threads.iter().find(|d| d.id == did)
                && self.composer.blank_conversation(draft)
                && let Some(project) = draft.project.as_ref().and_then(|p| self.project.destination(p))
            {
                return (
                    QuoteTarget::conversation(project, None),
                    format!("Project conversation in {}", project.name),
                );
            }
            return (QuoteTarget::Draft(did.to_string()), self.target_label(did));
        }
        if let Some(project) = self.state.draft_project().and_then(|p| self.project.destination(p)) {
            return (
                QuoteTarget::new_in_project(project),
                format!("New thread in {}", project.name),
            );
        }
        (QuoteTarget::NewThread, "New thread".to_string())
    }

    pub(crate) fn accepts_image_quote(&self, target: &QuoteTarget) -> bool {
        match target {
            QuoteTarget::Thread(thread)
            | QuoteTarget::Conversation {
                thread: Some(thread), ..
            } => self.state.accepts_attachments(thread),
            QuoteTarget::Draft(key) => {
                !self
                    .composer
                    .unsent_threads
                    .iter()
                    .any(|draft| &draft.id == key && draft.side.is_some())
                    && !(self.state.in_side() && self.composer.active_unsent.as_ref() == Some(key))
            }
            QuoteTarget::NewThread | QuoteTarget::NewInProject(_) | QuoteTarget::Conversation { thread: None, .. } => {
                true
            }
        }
    }

    /// Whether a quote for `target` may hold pictures. No target is the new
    /// draft a quote starts when neither a thread nor a draft is in view.
    fn takes_pictures(&self, target: Option<&QuoteTarget>) -> bool {
        target.map_or(!self.state.takes_text_only(), |target| self.accepts_image_quote(target))
    }

    /// Why the message box in view takes no pictures, when it takes none.
    pub(crate) fn pictures_refused_in_view(&self) -> Option<&'static str> {
        let target = self.composer.quote_target_in_view(&self.state);
        if self.takes_pictures(target.as_ref()) {
            None
        } else if self.state.takes_text_only() || self.state.task_parent().is_some() {
            Some("The message box here takes text only.")
        } else {
            Some("Wait for the thread to load.")
        }
    }

    /// What to tell a person who adds the picture `name` to the message in
    /// view when it already holds as many images as one message may.
    pub(crate) fn image_limit_notice_in_view(&self, name: &str) -> Option<String> {
        if self.composer.current_image_count(&self.state) < crate::agent::types::MAX_SEND_IMAGES {
            return None;
        }
        let mut skipped = SkippedAtLimit::default();
        skipped.record(name);
        skipped.notice("Image", crate::agent::types::MAX_SEND_IMAGES)
    }

    pub(crate) fn unsent_drafts(&self) -> &[UnsentThreadDraft] {
        &self.composer.unsent_threads
    }

    pub(crate) fn visible_drafts(&self) -> impl Iterator<Item = &UnsentThreadDraft> {
        self.unsent_drafts()
            .iter()
            .filter(|draft| !self.composer.blank_conversation(draft))
    }

    /// Display title for a thread ID or unsent draft ID.
    pub(crate) fn target_label(&self, key: &str) -> String {
        if let Some(draft) = self.composer.unsent_threads.iter().find(|d| d.id == key) {
            return draft.title();
        }
        if let Some(thread) = self.state.threads().iter().find(|t| t.thread == key)
            && !thread.title.trim().is_empty()
        {
            return thread.title.clone();
        }
        if self.state.thread() == Some(key)
            && let Some(title) = self.state.title()
            && !title.trim().is_empty()
        {
            return title.to_string();
        }
        "New thread".to_string()
    }

    pub(crate) fn active_use_allowances(&self) -> Vec<VisualShareTarget> {
        self.shares.active_use_allowances(&self.state)
    }

    pub(crate) fn active_live_turn_uses(&self) -> Vec<VisualShareTarget> {
        self.shares.active_live_turn_uses(&self.state)
    }

    pub(crate) fn staged_once_use(&self) -> Option<VisualShareTarget> {
        self.shares.staged_once_use(&self.state)
    }

    #[cfg(test)]
    pub(crate) fn default_visual_target(&self) -> Option<VisualShareTarget> {
        self.desktop.default_visual_target()
    }

    pub(crate) fn composer_placeholder(&self) -> String {
        self.asks
            .composer_placeholder(&self.state, self.composer.has_current_quotes(&self.state))
    }

    pub(crate) fn has_staged_quotes(&self) -> bool {
        self.composer.has_current_quotes(&self.state)
    }

    /// Pure read-only calculation of the open slash menu, if any.
    pub(crate) fn menu(&self) -> Option<Menu> {
        if self.asks.pending_question.is_some()
            || self.asks.question_prompt(&self.state).is_some()
            || self.state.needs_first_run_card()
            || self.state.list_view()
            || self.in_hand.confirm_delete()
            || self.confirm_promotion()
            || self.project_form_open()
        {
            return None;
        }
        self.slash_menu
            .open_for(&self.composer.current_draft, self.composer.caret?, &self.state)
    }
}
