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
mod composer;
mod desktop;
mod fetches;
mod fulcrum;
mod project;
mod questions;
mod reconcile;
mod send;
mod shares;
mod slash_menu;
mod snapshot;
mod threads_in_hand;
mod types;
mod unfolded;

use asks::{Asks, PendingQuestionState, QueuedAsk, active_ask_queue, active_structured_question};
pub(crate) use composer::reconcile_draft_on_sent;
use composer::{Composer, draft_key};
use desktop::Desktop;
use fetches::CatalogFetches;
#[cfg(test)]
pub(crate) use fetches::should_reset_offer_on_menu_close;
pub(crate) use project::{
    ProjectFormState, browse_start_path, display_folder_path, join_project_place, validate_project_form,
};
use shares::Shares;
use slash_menu::SlashMenu;
#[cfg(test)]
pub(crate) use slash_menu::list_for_key;
pub(crate) use snapshot::AgentRenderSnapshot;
use threads_in_hand::ThreadsInHand;
pub(crate) use types::*;
use unfolded::Unfolded;

use std::collections::BTreeMap;

use super::state::AgentState;
use super::types::{AgentCommand, AgentEvent};
use crate::agent::slash::{self, Menu};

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
}

impl AgentController {
    pub(crate) fn new(configured: bool) -> Self {
        let state = AgentState::new(configured);
        let seen_catalog_epoch = state.catalog_epoch;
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
        }
    }

    pub(crate) fn state(&self) -> &AgentState {
        &self.state
    }

    #[cfg(test)]
    pub(crate) fn drawer_up(&self) -> bool {
        self.drawer_up
    }

    #[cfg(test)]
    pub(crate) fn draft_for(&self, key: &str) -> Option<&str> {
        self.composer.drafts.get(key).map(String::as_str)
    }

    pub(crate) fn project(&self) -> &ProjectFormState {
        &self.project
    }

    pub(crate) fn confirm_delete(&self) -> bool {
        self.in_hand.confirm_delete()
    }

    /// Whether a composer Share popover is currently open.
    pub(crate) fn share_menu_open(&self) -> bool {
        self.shares.share_menu_open()
    }

    /// Current structured Q&A ask snapshot without cloning full `AgentState`.
    pub(crate) fn pending_question(&self) -> Option<PendingQuestionSnapshot> {
        self.asks.pending_question_snapshot(&self.state)
    }

    /// Current head of the unified docked-ask queue without cloning full `AgentState`.
    pub(crate) fn pending_ask(&self) -> Option<PendingAskSnapshot> {
        let pq = self.asks.pending_question_snapshot(&self.state);
        self.asks.pending_ask_snapshot(&self.state, pq.as_ref())
    }

    pub(crate) fn current_draft(&self) -> &str {
        &self.composer.current_draft
    }

    pub(crate) fn project_form_open(&self) -> bool {
        self.project.making && self.state.thread.is_some() && !self.state.list_view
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
        self.asks.composer_placeholder(&self.state)
    }

    /// Pure read-only calculation of the open slash menu, if any.
    pub(crate) fn menu(&self) -> Option<Menu> {
        if self.asks.pending_question.is_some()
            || self.state.needs_first_run_card()
            || self.state.list_view
            || self.in_hand.confirm_delete()
            || self.project_form_open()
        {
            return None;
        }
        self.slash_menu.open_for(&self.composer.current_draft, &self.state)
    }

    fn reset_ephemeral_drawer_ui(&mut self) {
        self.asks.drawer_reset(&mut self.composer.drafts);
        self.composer.current_draft.clear();
        self.in_hand.cancel_delete();
        // Where home is does not change with the drawer going up and away.
        self.project = ProjectFormState {
            browse_home: self.project.browse_home.take(),
            ..ProjectFormState::default()
        };
        self.unfolded.fold_all();
        self.slash_menu.drawer_reset();
        self.composer.said_of = None;
        self.fetches.drawer_reset(&self.state);
        self.shares.close_share_menu();
        self.was_choosing = self.state.needs_first_run_card();
    }

    /// Handles an event arriving from Lever's surface socket.
    pub(crate) fn handle_event(&mut self, event: AgentEvent) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        // Reclassify `EndRefused` as an open-thread `Error` or `RowRefused` before handling.
        let event = self.state.placed(event);
        // Wait for Lever's `Lifecycle` confirmation before dropping drafts/shares (archive/delete may be refused).
        if let AgentEvent::Lifecycle { thread, .. } = &event {
            self.forget_ended_thread(thread, &mut effects);
        }
        let is_sent = matches!(
            event,
            AgentEvent::Sent { .. } | AgentEvent::SteerTaken { .. } | AgentEvent::QueueTaken { .. }
        );
        let is_disconnected = matches!(event, AgentEvent::Disconnected);
        let is_lifecycle = matches!(event, AgentEvent::Lifecycle { .. });
        let is_project_made = matches!(event, AgentEvent::ProjectMade { .. });
        let is_error = matches!(event, AgentEvent::Error { .. });
        self.in_hand.on_event(&event, &mut effects);
        let (error_code, error_request) = match &event {
            AgentEvent::Error { code, request, .. } => (Some(code.clone()), request.clone()),
            _ => (None, None),
        };
        let resolved_share_request = match &event {
            AgentEvent::ShareRequest { request, .. } if request.state != super::types::RequestState::Waiting => Some((
                request.id.clone(),
                request.state == super::types::RequestState::Withdrawn,
            )),
            _ => None,
        };
        let dirs_listing = match &event {
            AgentEvent::Dirs(listing) => Some(listing.clone()),
            _ => None,
        };
        let should_scroll = matches!(
            event,
            AgentEvent::Message { .. }
                | AgentEvent::TurnContext { .. }
                | AgentEvent::TurnShares { .. }
                | AgentEvent::Steered { .. }
                | AgentEvent::Queued { .. }
                | AgentEvent::Act { .. }
                | AgentEvent::Note { .. }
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

        let prev_mark = self.state.mark;
        let prev_shows_stop = self.state.mark_shows_stop();
        let was_sign_in_launched = self.state.sign_in_launched;
        let changed = self.state.apply(event, self.drawer_up);
        let sign_in_finished =
            self.drawer_up && was_sign_in_launched && !self.state.sign_in_launched && self.state.error.is_none();
        let needs_status_refresh = changed && (turn_ended || (is_sent && !self.state.harness_started));
        if needs_status_refresh && self.state.configured {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
        }

        let next_mark = self.state.mark;
        let mark_changed = next_mark != prev_mark;
        let stop_changed = self.state.mark_shows_stop() != prev_shows_stop;
        if mark_changed {
            effects.push(AgentEffect::LogMarkChange {
                prev: prev_mark,
                next: next_mark,
            });
        }
        effects.push(AgentEffect::SyncMarkOverlay);
        if mark_changed || stop_changed {
            effects.push(AgentEffect::NotifyMarkOverlay);
        }

        let mut notify_drawer = false;
        if self.drawer_up {
            if (self.state.list_view || self.state.thread.is_none()) && self.project.close() {
                notify_drawer = true;
            }
            if is_lifecycle && self.state.list_view {
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            if (is_disconnected || (is_error && error_request.is_none())) && self.project.on_agent_error() {
                notify_drawer = true;
            }
            if is_project_made && self.project.making {
                self.project.close();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                effects.push(AgentEffect::SyncAgentView);
                notify_drawer = true;
            }
        }
        // Refresh view when `browse_home` is learned even if the folder popup is closed (`~` formatting).
        if let Some(listing) = dirs_listing {
            let learned = self.project.browse_home.as_deref() != Some(listing.home.as_str());
            if self.project.on_dirs_listed(listing) || learned {
                effects.push(AgentEffect::SyncAgentView);
                notify_drawer = true;
            }
        }

        self.shares.share_request_resolved(resolved_share_request, &mut effects);

        if is_disconnected {
            self.asks.take_pending_question(&mut self.composer.drafts, true);
            self.composer.submitted = None;
            self.shares.disconnected(&self.state, &mut effects);
        }

        if is_error {
            self.shares
                .lever_refused(&self.state, &error_request, error_code.as_ref(), &mut effects);
        }
        if is_sent {
            self.shares.sent(&self.state, &mut effects);
            if let Some((key, submitted_text)) = self.composer.submitted.take() {
                let new_key = draft_key(&self.state);
                let open_input = self.drawer_up.then_some(self.composer.current_draft.as_str());
                if let Some(next) =
                    reconcile_draft_on_sent(&mut self.composer.drafts, &key, &new_key, &submitted_text, open_input)
                {
                    self.slash_menu.forget_dismissal_unless_for(&next);
                    self.composer.current_draft = next.clone();
                    effects.push(AgentEffect::SetComposerText(next));
                }
            }
            if self.drawer_up {
                effects.push(AgentEffect::ScrollToBottomIfNearBottom);
                notify_drawer = true;
            }
        } else if changed && should_scroll && self.drawer_up {
            effects.push(AgentEffect::ScrollToBottomIfNearBottom);
            notify_drawer = true;
        }

        self.sync_pending_question(&mut effects);
        self.in_hand
            .mark_thread_in_front_seen(&self.state, self.drawer_up, &mut effects);

        if self.drawer_up {
            self.reconcile_ui(&mut effects);
            if sign_in_finished && !effects.iter().any(|e| matches!(e, AgentEffect::AgentKeyboard(true))) {
                effects.push(AgentEffect::AgentKeyboard(true));
            }
        }

        if mark_changed || stop_changed {
            effects.push(AgentEffect::RefreshWindows);
        } else if (changed || notify_drawer) && self.drawer_up {
            effects.push(AgentEffect::NotifyDrawer);
        }

        effects
    }

    /// Handles an intent from the person or shell.
    pub(crate) fn handle_intent(&mut self, intent: AgentIntent) -> Vec<AgentEffect> {
        let mut effects = Vec::new();
        match intent {
            AgentIntent::DrawerOpened => {
                self.drawer_up = true;
                self.reset_ephemeral_drawer_ui();
                let prev_mark = self.state.mark;
                if self.state.on_drawer_opened() {
                    effects.push(AgentEffect::LogMarkChange {
                        prev: prev_mark,
                        next: self.state.mark,
                    });
                }
                let draft = self
                    .composer
                    .drafts
                    .get(&draft_key(&self.state))
                    .cloned()
                    .unwrap_or_default();
                self.composer.current_draft = draft.clone();
                if !draft.is_empty() {
                    effects.push(AgentEffect::SetComposerText(draft));
                }
                self.sync_pending_question(&mut effects);
                if !self.state.turns.is_empty() {
                    effects.push(AgentEffect::ScrollToBottom);
                }
                let target = if self.state.list_view || self.state.needs_first_run_card() {
                    FocusTarget::Surface
                } else {
                    FocusTarget::Composer
                };
                effects.push(AgentEffect::Focus(target));
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
                }
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::SyncMarkOverlay);
                effects.push(AgentEffect::AgentKeyboard(true));
                effects.push(AgentEffect::RefreshWindows);
            }
            AgentIntent::DrawerClosed => {
                self.drawer_up = false;
                let prev_mark = self.state.mark;
                if self.state.on_drawer_closed() {
                    effects.push(AgentEffect::LogMarkChange {
                        prev: prev_mark,
                        next: self.state.mark,
                    });
                }
                self.reset_ephemeral_drawer_ui();
                effects.push(AgentEffect::SyncMarkOverlay);
                effects.push(AgentEffect::AgentKeyboard(false));
                effects.push(AgentEffect::RefreshWindows);
            }
            AgentIntent::TakeKeyboard => {
                let target = if self.state.list_view || self.state.needs_first_run_card() {
                    FocusTarget::Surface
                } else {
                    FocusTarget::Composer
                };
                effects.push(AgentEffect::Focus(target));
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RefreshStatus));
                }
                effects.push(AgentEffect::AgentKeyboard(true));
            }
            AgentIntent::DraftChanged(text) => {
                if let Some(pq) = &mut self.asks.pending_question {
                    let req_id = pq.request_id.clone();
                    let active_qid = self
                        .state
                        .turns
                        .iter()
                        .flat_map(|t| t.requests.iter())
                        .find(|r| r.id == req_id)
                        .and_then(|r| r.questions.get(pq.question_index))
                        .map(|q| q.id.clone());
                    self.composer.current_draft = text.clone();
                    if let Some(qid) = active_qid {
                        pq.drafts.entry(qid).or_default().custom = text;
                    }
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                    return effects;
                }
                let text_changed = text != self.composer.current_draft;
                self.composer.current_draft = text.clone();
                self.slash_menu.forget_dismissal_unless_for(&text);
                if !self.state.list_view {
                    if text_changed && self.composer.said_of.as_deref() != Some(text.as_str()) {
                        self.composer.said_of = None;
                        self.state.error = None;
                    }
                    let key = draft_key(&self.state);
                    if text.trim().is_empty() || slash::is_drawer_command(&text) {
                        self.composer.drafts.remove(&key);
                    } else {
                        self.composer.drafts.insert(key, text);
                    }
                }
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::ProjectNameChanged(name) => self.project.name_changed(&mut self.state, name, &mut effects),
            AgentIntent::ProjectFolderChanged(folder) => {
                self.project.folder_changed(&mut self.state, folder, &mut effects);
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
                if !effects.iter().any(|e| matches!(e, AgentEffect::Focus(_))) {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            AgentIntent::HoverMenuRow(at) => {
                if self.slash_menu.highlight != at {
                    self.slash_menu.highlight = at;
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StepMenu(by) => {
                if let Some(menu) = self.menu() {
                    let rows = menu.items.len() as isize;
                    if rows > 0 {
                        self.slash_menu.highlight = (self.slash_menu.highlight as isize + by).rem_euclid(rows) as usize;
                        effects.push(AgentEffect::NotifyDrawer);
                    }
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
                if self.shares.share_menu_open() {
                    self.shares.close_share_menu();
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.in_hand.confirm_delete() {
                    self.apply_action(ThreadAction::CancelDelete, &mut effects);
                } else if self.project_form_open() {
                    self.apply_action(ThreadAction::CancelMakeProject, &mut effects);
                } else if self.menu().is_some() {
                    self.slash_menu.dismiss_for(self.composer.current_draft.clone());
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StopTurn => {
                self.stop_turn(&mut effects);
            }
            // Re-send stop even on `StopAllFromCompositor` so it queues behind any in-flight share-worker resume.
            AgentIntent::StopAllFromMark | AgentIntent::StopAllFromCompositor => {
                self.stop_all_hands(&mut effects);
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
            AgentIntent::AskToggleCollapsed => self.asks.toggle_collapsed(&self.state, &mut effects),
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
            AgentIntent::Action(action) => {
                self.apply_action(action, &mut effects);
            }
            #[cfg(any(test, feature = "gallery"))]
            AgentIntent::SharesChanged(allowances) => {
                let active_uses = self.state.active_uses.clone();
                let active_streams = self.state.active_streams.clone();
                let stopped = self.state.hands_stopped;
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
                if self.state.set_ask_threads(threads) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::RootState { yolo, allowances } => {
                if self.state.set_root_state(yolo, allowances) {
                    effects.push(AgentEffect::SyncMarkOverlay);
                    effects.push(AgentEffect::NotifyMarkOverlay);
                    effects.push(AgentEffect::RefreshWindows);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::SwitchYoloMode(on) => {
                effects.push(AgentEffect::Root(if on {
                    RootOp::AskYoloMode
                } else {
                    RootOp::YoloModeOff
                }));
            }
            AgentIntent::SwitchRootAllowance(on) => {
                if let Some(thread) = self.state.thread.clone() {
                    effects.push(AgentEffect::Root(if on {
                        RootOp::AskRootAllowance(thread)
                    } else {
                        RootOp::EndRootAllowance(thread)
                    }));
                }
            }
            AgentIntent::RootAskFailed(message) => {
                self.state.error = Some(message);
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
                self.shares
                    .grant_failed(&self.state, &thread, &request, kind, &target, &mut effects);
                self.state.share_grant_failed(request.as_deref(), message);
                if request.is_none() {
                    self.project.on_agent_error();
                }
                if self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::SendNotSent { message } => {
                // Keep `hands_stopped` true so the retry resumes Fulcrum before sending.
                self.state.hands_stopped = true;
                self.composer.submitted = None;
                self.shares.restore_unsent_picks();
                self.shares.revoke_unsent_shares(&self.state, &mut effects);
                self.state.share_grant_failed(None, message);
                if self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::ModelPickerFreeModels(enabled) => {
                self.set_composer_text("", &mut effects);
                if !self.apply_action(ThreadAction::ChooseFreeModels(enabled), &mut effects) {
                    self.reconcile_ui(&mut effects);
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::PickerOpened => {
                self.fetches.picker_opened();
                self.shares.close_share_menu();
                self.fetches.ask_for_picker(&mut self.state, &mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::PickerClosed => {
                self.fetches.picker_closed(&self.state);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Pick(run) => {
                self.run_with(run, false, &mut effects);
                effects.push(AgentEffect::SyncAgentView);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::SignInLaunchResult(result) => {
                if let Err(error) = result {
                    self.state.sign_in_launched = false;
                    self.state.error = Some(error);
                    effects.push(AgentEffect::SyncAgentView);
                    if self.drawer_up {
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
        }
        self.in_hand
            .mark_thread_in_front_seen(&self.state, self.drawer_up, &mut effects);
        effects
    }

    fn forget_ended_thread(&mut self, thread: &str, effects: &mut Vec<AgentEffect>) {
        self.composer.drafts.remove(thread);
        self.shares.forget_ended_thread(thread, effects);
    }
}
