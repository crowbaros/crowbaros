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
mod handle;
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
use composer::{Composer, draft_key};
pub(crate) use composer::{compose_message_with_quotes, reconcile_draft_on_sent};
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
use crate::agent::slash::Menu;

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
        self.project.making && self.state.thread().is_some() && !self.state.list_view()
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
        self.asks
            .composer_placeholder(&self.state, self.composer.has_current_quotes(&self.state))
    }

    pub(crate) fn has_staged_quotes(&self) -> bool {
        self.composer.has_current_quotes(&self.state)
    }

    /// Pure read-only calculation of the open slash menu, if any.
    pub(crate) fn menu(&self) -> Option<Menu> {
        if self.asks.pending_question.is_some()
            || self.state.needs_first_run_card()
            || self.state.list_view()
            || self.in_hand.confirm_delete()
            || self.project_form_open()
        {
            return None;
        }
        self.slash_menu.open_for(&self.composer.current_draft, &self.state)
    }
}
