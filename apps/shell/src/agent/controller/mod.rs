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
mod questions;
mod send;
mod shares;
mod types;

pub(crate) use types::*;
use types::{
    AllowanceHolder, AllowanceKey, DEFAULT_COMPOSER_PLACEHOLDER, PendingNewThreadShares, PendingQuestionState,
    QueuedAsk, SavedQuestionProgress, UnsentAttach,
};

use std::collections::{BTreeMap, HashMap, HashSet};

use super::state::AgentState;
use super::types::{AgentCommand, AgentEvent, DirListing, ListSnapshot, draft_after_send};
use crate::compositor::Snapshot;
use crate::drawer::WINDOW_APP_ID;
use crate::slash::{self, Menu, MenuKind, Wants};

/// Deep in-process MVU controller owning all Agent domain and drawer UI state.
#[derive(Debug)]
pub(crate) struct AgentController {
    state: AgentState,
    drawer_up: bool,
    drafts: HashMap<String, String>,
    current_draft: String,
    submitted: Option<(String, String)>,
    confirm_delete: bool,
    /// The thread the delete question is about, when it was asked from a
    /// row of the list and not of the thread in front.
    delete_target: Option<String>,
    /// The threads the person asked to copy, whose Markdown has yet to come.
    copying: HashSet<String>,
    /// The thread in front that the person marked unread: it stays so while
    /// it stays in front.
    kept_unread: Option<String>,
    /// The thread in front that Lever has given the shell: one the person
    /// picked is not looked at until it has opened, and never if it could
    /// not be.
    opened: Option<String>,
    /// The thread Lever was last told the person looked at, until its list
    /// says so too.
    seen_sent: Option<String>,
    project: ProjectFormState,
    expanded_acts: HashSet<String>,
    whole_acts: HashSet<String>,
    expanded_context: HashSet<u64>,
    opened_turns: HashSet<u64>,
    expanded_subagents: HashSet<String>,
    highlight: usize,
    list_for: String,
    dismissed: Option<String>,
    said_of: Option<String>,
    provider: Option<String>,
    effort_after: Option<String>,
    seen_catalog_epoch: u64,
    last_menu_kind: Option<MenuKind>,
    asked_offer: bool,
    asked_instances: bool,
    asked_instance_offers: HashSet<String>,
    /// The picker of Model, effort, and mode is up.
    picker_open: bool,
    /// Which composer Share popover is up, if any.
    share_menu: Option<ShareMenuKind>,
    /// Selected target inside the open Visual Share popover.
    visual_picker_target: Option<VisualShareTarget>,
    /// Whether at least one `DesktopSnapshot` has been observed.
    desktop_known: bool,
    /// Active workspace reported by Fulcrum's latest snapshot.
    active_workspace: i32,
    /// Last non-Agent active window ID behind the Agent's surface (default when
    /// opening the Window picker; never moves an already-pinned target).
    last_active_window: Option<String>,
    /// Open non-Agent windows from Fulcrum's latest snapshot.
    shareable_windows: Vec<ShareableWindow>,
    /// Connected display names from Fulcrum.
    shareable_displays: Vec<String>,
    /// True once Fulcrum has supplied an authoritative display list so cached
    /// window `output` names never reintroduce a disconnected display.
    displays_authoritative: bool,
    /// Clipboard share mode staged on a new thread before its first message is sent.
    new_thread_clipboard: ClipboardShareMode,
    /// Visual share mode staged on a new thread before its first message is sent.
    new_thread_visual: VisualShareMode,
    /// Use share mode staged on a new thread before its first message is sent.
    new_thread_use: VisualShareMode,
    /// Existing threads with a one-shot clipboard share staged for their next send.
    pending_once_clipboard: HashSet<String>,
    /// Existing threads with a one-shot visual share staged for their next send.
    pending_once_visual: HashMap<String, VisualShareTarget>,
    /// Existing threads with a turn-scoped (`once`) use share staged for their next send.
    pending_once_use: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(clipboard, allowance)` before
    /// Fulcrum's `SharesChanged` event returns, so a quick `Enter` or off-click
    /// stays synchronized with the pending grant.
    pending_clipboard_allowance: HashSet<String>,
    /// Existing threads with an in-flight `GrantShare(window|display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pending_visual_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads with an in-flight `GrantShare(use_window|use_display, allowance)` before
    /// Fulcrum's `SharesChanged` event returns.
    pending_use_allowance: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled clipboard Allowance should attach once on the next send.
    clipboard_attach_on_next_send: HashSet<String>,
    /// Existing threads whose newly enabled visual Allowance should attach once on the next send.
    visual_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Existing threads whose newly enabled use Allowance should attach once on the next send.
    use_attach_on_next_send: HashMap<String, VisualShareTarget>,
    /// Monotonic counter for new-thread `pending:<hex>` share keys.
    pending_share_seq: u64,
    /// The person stopped the Agent's hands and Fulcrum has not yet reported
    /// `stopped: true`, so an earlier `stopped: false` still in flight must
    /// not clear the stop.
    stop_unconfirmed: bool,
    /// New-thread pending shares waiting for Lever's `Sent { thread }`.
    pending_new_thread_shares: Option<PendingNewThreadShares>,
    /// Existing-thread one-shot grants (paired with their single-use token)
    /// awaiting Lever's `Sent` reply so a rejected send revokes only those
    /// exact unused tokens in Fulcrum.
    pending_once_sends: Vec<(AllowanceKey, Option<String>)>,
    /// An existing thread's attach-on-next-send flags as they stood when the
    /// send awaiting Lever's `Sent` began, so a send that never reached Lever
    /// can attach its Allowances again.
    unsent_attach: Option<UnsentAttach>,
    /// Active and provisional Allowance holders per `(thread, kind, target)`.
    allowance_holders: HashMap<AllowanceKey, HashSet<AllowanceHolder>>,
    /// Keys where a failed Share card deferred revoking its Allowance because
    /// another provisional holder was still in flight; if that holder later
    /// fails and leaves zero holders, the orphaned Allowance is revoked.
    orphaned_allowances: HashSet<AllowanceKey>,
    /// In-flight Share card answers keyed by exact `request_id`:
    /// `(key, is_allowance)`.
    pending_share_answers: HashMap<String, (AllowanceKey, bool)>,
    asked_efforts: HashSet<String>,
    asked_commands: Option<Option<String>>,
    /// Lever was asked where the person's home is, on this connection.
    asked_home: bool,
    was_choosing: bool,
    pending_question: Option<PendingQuestionState>,
    saved_question_progress: HashMap<String, SavedQuestionProgress>,
    collapsed_ask_id: Option<String>,
    last_composer_placeholder: String,
}

impl AgentController {
    pub(crate) fn new(configured: bool) -> Self {
        let state = AgentState::new(configured);
        let seen_catalog_epoch = state.catalog_epoch;
        let was_choosing = state.needs_first_run_card();
        Self {
            state,
            drawer_up: false,
            drafts: HashMap::new(),
            current_draft: String::new(),
            submitted: None,
            confirm_delete: false,
            delete_target: None,
            copying: HashSet::new(),
            kept_unread: None,
            opened: None,
            seen_sent: None,
            project: ProjectFormState::default(),
            expanded_acts: HashSet::new(),
            whole_acts: HashSet::new(),
            expanded_context: HashSet::new(),
            opened_turns: HashSet::new(),
            expanded_subagents: HashSet::new(),
            highlight: 0,
            list_for: String::new(),
            dismissed: None,
            said_of: None,
            provider: None,
            effort_after: None,
            seen_catalog_epoch,
            last_menu_kind: None,
            asked_offer: false,
            asked_instances: false,
            asked_instance_offers: HashSet::new(),
            picker_open: false,
            share_menu: None,
            visual_picker_target: None,
            desktop_known: false,
            active_workspace: 1,
            last_active_window: None,
            shareable_windows: Vec::new(),
            shareable_displays: Vec::new(),
            displays_authoritative: false,
            new_thread_clipboard: ClipboardShareMode::Off,
            new_thread_visual: VisualShareMode::Off,
            new_thread_use: VisualShareMode::Off,
            pending_once_clipboard: HashSet::new(),
            pending_once_visual: HashMap::new(),
            pending_once_use: HashMap::new(),
            pending_clipboard_allowance: HashSet::new(),
            pending_visual_allowance: HashMap::new(),
            pending_use_allowance: HashMap::new(),
            clipboard_attach_on_next_send: HashSet::new(),
            visual_attach_on_next_send: HashMap::new(),
            use_attach_on_next_send: HashMap::new(),
            pending_share_seq: 0,
            stop_unconfirmed: false,
            pending_new_thread_shares: None,
            pending_once_sends: Vec::new(),
            unsent_attach: None,
            allowance_holders: HashMap::new(),
            orphaned_allowances: HashSet::new(),
            pending_share_answers: HashMap::new(),
            asked_efforts: HashSet::new(),
            asked_commands: None,
            asked_home: false,
            was_choosing,
            pending_question: None,
            saved_question_progress: HashMap::new(),
            collapsed_ask_id: None,
            last_composer_placeholder: DEFAULT_COMPOSER_PLACEHOLDER.to_string(),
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
        self.drafts.get(key).map(String::as_str)
    }

    pub(crate) fn project(&self) -> &ProjectFormState {
        &self.project
    }

    pub(crate) fn confirm_delete(&self) -> bool {
        self.confirm_delete
    }

    /// Whether a composer Share popover is currently open.
    pub(crate) fn share_menu_open(&self) -> bool {
        self.share_menu.is_some()
    }

    /// Current structured Q&A ask snapshot without cloning full `AgentState`.
    pub(crate) fn pending_question(&self) -> Option<PendingQuestionSnapshot> {
        self.pending_question_snapshot()
    }

    /// Current head of the unified docked-ask queue without cloning full `AgentState`.
    pub(crate) fn pending_ask(&self) -> Option<PendingAskSnapshot> {
        let pq = self.pending_question_snapshot();
        self.pending_ask_snapshot(pq.as_ref())
    }

    pub(crate) fn current_draft(&self) -> &str {
        &self.current_draft
    }

    pub(crate) fn project_form_open(&self) -> bool {
        self.project.making && self.state.thread.is_some() && !self.state.list_view
    }

    /// Active clipboard share mode for the currently open thread (or new thread).
    pub(crate) fn current_clipboard_share(&self) -> ClipboardShareMode {
        match self.state.thread.as_deref() {
            Some(tid) => {
                if self.state.has_clipboard_allowance(tid) || self.pending_clipboard_allowance.contains(tid) {
                    ClipboardShareMode::Allowance
                } else if self.pending_once_clipboard.contains(tid) {
                    ClipboardShareMode::Once
                } else {
                    ClipboardShareMode::Off
                }
            }
            None => self.new_thread_clipboard,
        }
    }

    /// Active visual (Window or Display) share mode for the currently open thread (or new thread).
    pub(crate) fn current_visual_share(&self) -> VisualShareMode {
        match self.state.thread.as_deref() {
            Some(tid) => {
                if let Some(target) = self.pending_visual_allowance.get(tid) {
                    VisualShareMode::Allowance(target.clone())
                } else if let Some((kind, target)) = self.state.visual_allowance(tid)
                    && let Some(parsed) = VisualShareTarget::from_kind_target(&kind, target)
                {
                    VisualShareMode::Allowance(parsed)
                } else if let Some(target) = self.pending_once_visual.get(tid) {
                    VisualShareMode::Once(target.clone())
                } else {
                    VisualShareMode::Off
                }
            }
            None => self.new_thread_visual.clone(),
        }
    }

    /// All live (or in-flight) visual Allowances on the currently open thread.
    pub(crate) fn active_visual_allowances(&self) -> Vec<VisualShareTarget> {
        match self.state.thread.as_deref() {
            Some(tid) => {
                let mut out: Vec<VisualShareTarget> = self
                    .state
                    .visual_allowances(tid)
                    .into_iter()
                    .filter_map(|(k, t)| VisualShareTarget::from_kind_target(&k, t))
                    .collect();
                if let Some(pending) = self.pending_visual_allowance.get(tid)
                    && !out.contains(pending)
                {
                    out.insert(0, pending.clone());
                }
                out
            }
            None => match &self.new_thread_visual {
                VisualShareMode::Allowance(target) => vec![target.clone()],
                _ => Vec::new(),
            },
        }
    }

    /// Staged or active use share mode for the currently open thread (or new thread).
    pub(crate) fn current_use_share(&self) -> VisualShareMode {
        match self.state.thread.as_deref() {
            Some(tid) => {
                if let Some(target) = self.pending_use_allowance.get(tid) {
                    VisualShareMode::Allowance(target.clone())
                } else if let Some((kind, target)) = self.state.use_allowances(tid).into_iter().next()
                    && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, target)
                {
                    VisualShareMode::Allowance(parsed)
                } else if let Some(target) = self.pending_once_use.get(tid) {
                    VisualShareMode::Once(target.clone())
                } else if let Some((kind, target)) = self.state.turn_uses(tid).into_iter().next()
                    && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, target)
                {
                    VisualShareMode::Once(parsed)
                } else {
                    VisualShareMode::Off
                }
            }
            None => self.new_thread_use.clone(),
        }
    }

    /// All live (or in-flight) use Allowances on the currently open thread.
    pub(crate) fn active_use_allowances(&self) -> Vec<VisualShareTarget> {
        match self.state.thread.as_deref() {
            Some(tid) => {
                let mut out: Vec<VisualShareTarget> = self
                    .state
                    .use_allowances(tid)
                    .into_iter()
                    .filter_map(|(k, t)| VisualShareTarget::from_use_kind_target(&k, t))
                    .collect();
                if let Some(pending) = self.pending_use_allowance.get(tid)
                    && !out.contains(pending)
                {
                    out.insert(0, pending.clone());
                }
                out
            }
            None => match &self.new_thread_use {
                VisualShareMode::Allowance(target) => vec![target.clone()],
                _ => Vec::new(),
            },
        }
    }

    /// All live turn-scoped (`once`) use shares confirmed in Fulcrum for the open thread.
    pub(crate) fn active_live_turn_uses(&self) -> Vec<VisualShareTarget> {
        let Some(tid) = self.state.thread.as_deref() else {
            return Vec::new();
        };
        let allowances = self.active_use_allowances();
        self.state
            .turn_uses(tid)
            .into_iter()
            .filter_map(|(k, t)| VisualShareTarget::from_use_kind_target(&k, t))
            .filter(|t| !allowances.contains(t))
            .collect()
    }

    /// Unsent staged `Once` use share for the current thread (or new thread),
    /// kept independent of `current_use_share()` so it stays visible and
    /// clearable even when the thread already holds a use Allowance.
    pub(crate) fn staged_once_use(&self) -> Option<VisualShareTarget> {
        match self.state.thread.as_deref() {
            Some(tid) => self.pending_once_use.get(tid).cloned(),
            None => match &self.new_thread_use {
                VisualShareMode::Once(target) => Some(target.clone()),
                _ => None,
            },
        }
    }

    /// Default visual Share target: the active window behind the Agent's surface
    /// on the current workspace, falling back to the topmost shareable window on
    /// the current workspace. Never silently defaults to a window on another
    /// workspace or to a whole display — those require explicit selection.
    pub(crate) fn default_visual_target(&self) -> Option<VisualShareTarget> {
        if let Some(id) = self.last_active_window.as_deref()
            && self
                .shareable_windows
                .iter()
                .any(|w| w.id == id && w.workspace == self.active_workspace)
        {
            return Some(VisualShareTarget::Window(id.to_string()));
        }
        self.shareable_windows
            .iter()
            .find(|w| w.workspace == self.active_workspace)
            .map(|w| VisualShareTarget::Window(w.id.clone()))
    }

    fn is_visual_target_live(&self, target: &VisualShareTarget) -> bool {
        if !self.desktop_known {
            return true;
        }
        match target {
            VisualShareTarget::Window(id) => self.shareable_windows.iter().any(|w| w.id == *id),
            VisualShareTarget::Display(name) => self.shareable_displays.iter().any(|d| d == name),
        }
    }

    /// Checks whether `target` can be visibly captured right now: displays must
    /// be connected, and windows must be open AND on `self.active_workspace`
    /// (Fulcrum refuses off-workspace captures with `not_visible`).
    fn check_visual_target_capturable_for(&self, target: &VisualShareTarget, for_use: bool) -> Result<(), String> {
        if !self.desktop_known {
            return Ok(());
        }
        match target {
            VisualShareTarget::Window(id) => {
                let Some(win) = self.shareable_windows.iter().find(|w| w.id == *id) else {
                    return Err("That window or display is no longer available.".to_string());
                };
                if win.workspace != self.active_workspace {
                    let verb = if for_use { "use" } else { "share" };
                    return Err(format!("Switch to workspace W{} to {verb} that window.", win.workspace));
                }
                Ok(())
            }
            VisualShareTarget::Display(name) => {
                if self.shareable_displays.iter().any(|d| d == name) {
                    Ok(())
                } else {
                    Err("That window or display is no longer available.".to_string())
                }
            }
        }
    }

    fn check_visual_target_capturable(&self, target: &VisualShareTarget) -> Result<(), String> {
        self.check_visual_target_capturable_for(target, false)
    }

    fn effective_visual_picker_target(&self) -> Option<VisualShareTarget> {
        if let Some(target) = self.visual_picker_target.as_ref()
            && self.check_visual_target_capturable(target).is_ok()
        {
            return Some(target.clone());
        }
        if self.share_menu == Some(ShareMenuKind::Use) {
            if let Some(staged) = self.staged_once_use()
                && self.check_visual_target_capturable(&staged).is_ok()
            {
                return Some(staged);
            }
            if let Some(active) = self.current_use_share().target().cloned()
                && self.check_visual_target_capturable(&active).is_ok()
            {
                return Some(active);
            }
        } else if let Some(active) = self.current_visual_share().target().cloned()
            && self.check_visual_target_capturable(&active).is_ok()
        {
            return Some(active);
        }
        self.default_visual_target()
    }

    /// Builds a narrow read-only snapshot for a single `AgentSurface::render`
    /// frame without cloning saved drafts, submission tracking, or fetch guards.
    pub(crate) fn render_snapshot(&self) -> AgentRenderSnapshot {
        let menu = self.menu();
        let list_snapshot = self.list_snapshot(menu.as_ref());
        let pending_question = self.pending_question_snapshot();
        let pending_ask = self.pending_ask_snapshot(pending_question.as_ref());
        AgentRenderSnapshot {
            state: self.state.clone(),
            draft: self.current_draft.clone(),
            menu,
            list_snapshot,
            highlight: self.highlight,
            confirm_delete: self.confirm_delete,
            delete_target: self.delete_target.clone(),
            looked_at: self.looked_at().map(str::to_string),
            project: self.project.clone(),
            project_form_open: self.project_form_open(),
            expanded_acts: self.expanded_acts.clone(),
            whole_acts: self.whole_acts.clone(),
            expanded_context: self.expanded_context.clone(),
            opened_turns: self.opened_turns.clone(),
            expanded_subagents: self.expanded_subagents.clone(),
            clipboard_share: self.current_clipboard_share(),
            visual_share: self.current_visual_share(),
            visual_allowances: self.active_visual_allowances(),
            use_share: self.current_use_share(),
            use_allowances: self.active_use_allowances(),
            live_turn_uses: self.active_live_turn_uses(),
            staged_once_use: self.staged_once_use(),
            share_menu: self.share_menu,
            visual_picker_target: self.effective_visual_picker_target(),
            shareable_windows: self.shareable_windows.clone(),
            shareable_displays: self.shareable_displays.clone(),
            active_window_id: self.last_active_window.clone(),
            active_workspace: self.active_workspace,
            pending_question,
            pending_ask,
        }
    }

    pub(crate) fn composer_placeholder(&self) -> String {
        match self.pending_question_snapshot() {
            Some(q) => {
                if q.active_question.options.is_empty() {
                    "Type your answer".to_string()
                } else {
                    "Type your own answer, or leave this blank to use the selected option".to_string()
                }
            }
            None => DEFAULT_COMPOSER_PLACEHOLDER.to_string(),
        }
    }

    /// Pure read-only calculation of the open slash menu, if any.
    pub(crate) fn menu(&self) -> Option<Menu> {
        if self.pending_question.is_some()
            || self.state.needs_first_run_card()
            || self.state.list_view
            || self.confirm_delete
            || self.project_form_open()
        {
            return None;
        }
        if self.dismissed.as_deref() == Some(self.current_draft.as_str()) {
            return None;
        }
        slash::menu(&self.current_draft, &self.state, self.provider.as_deref())
    }

    /// Snapshot of the open slash list for the control socket.
    pub(crate) fn list_snapshot(&self, menu: Option<&Menu>) -> Option<ListSnapshot> {
        menu.map(|menu| ListSnapshot {
            kind: format!("{:?}", menu.kind).to_lowercase(),
            items: menu.items.iter().map(|item| item.id.clone()).collect(),
            highlighted: menu
                .items
                .get(self.highlight.min(menu.items.len().saturating_sub(1)))
                .map(|item| item.id.clone()),
            provider: menu.provider.clone(),
            note: menu.note.clone(),
        })
    }

    fn reset_ephemeral_drawer_ui(&mut self) {
        self.take_pending_question(true);
        self.collapsed_ask_id = None;
        self.last_composer_placeholder = DEFAULT_COMPOSER_PLACEHOLDER.to_string();
        self.current_draft.clear();
        self.confirm_delete = false;
        self.delete_target = None;
        // Where home is does not change with the drawer going up and away.
        self.project = ProjectFormState {
            browse_home: self.project.browse_home.take(),
            ..ProjectFormState::default()
        };
        self.expanded_acts.clear();
        self.whole_acts.clear();
        self.expanded_context.clear();
        self.opened_turns.clear();
        self.expanded_subagents.clear();
        self.highlight = 0;
        self.list_for.clear();
        self.dismissed = None;
        self.said_of = None;
        self.provider = None;
        self.effort_after = None;
        self.seen_catalog_epoch = self.state.catalog_epoch;
        self.last_menu_kind = None;
        self.asked_offer = false;
        self.asked_instances = false;
        self.asked_instance_offers.clear();
        self.asked_efforts.clear();
        self.asked_commands = None;
        self.picker_open = false;
        self.share_menu = None;
        self.visual_picker_target = None;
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
        // Re-announce seen state across reconnects in case the prior command was lost.
        if matches!(event, AgentEvent::Connected { .. } | AgentEvent::Disconnected) {
            self.seen_sent = None;
        }
        // Clear `opened` offline so turns finishing while disconnected wait until Lever re-delivers the thread.
        if matches!(event, AgentEvent::Disconnected) {
            self.opened = None;
        }
        // Mark `opened` on thread delivery or `Sent` (new threads skip `Resumed`).
        match &event {
            AgentEvent::Resumed(thread) | AgentEvent::Recovered(thread) => self.opened = Some(thread.thread.clone()),
            AgentEvent::Connected {
                resumed: Some(thread), ..
            } => self.opened = Some(thread.thread.clone()),
            AgentEvent::Sent { thread, .. } => self.opened = Some(thread.clone()),
            _ => {}
        }
        if let AgentEvent::Transcript { thread, markdown } = &event
            && self.copying.remove(thread)
        {
            effects.push(AgentEffect::Copy(markdown.clone()));
        }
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
            if (is_disconnected || (is_error && error_request.is_none())) && self.on_agent_error() {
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
            if self.on_dirs_listed(listing) || learned {
                effects.push(AgentEffect::SyncAgentView);
                notify_drawer = true;
            }
        }

        if let Some((req_id, withdrawn)) = resolved_share_request
            && let Some((key, is_allowance)) = self.pending_share_answers.remove(&req_id)
        {
            if withdrawn {
                self.release_failed_share_card(&key, &req_id, is_allowance, true, &mut effects);
            } else if is_allowance {
                // Card succeeded with an Allowance: any prior deferred orphan is now owned by this card.
                self.orphaned_allowances.remove(&key);
            } else if !matches!(key.kind.as_str(), "use_window" | "use_display") {
                // Revoke one-time card grants on resolution (even if unused); `use_*` grants last the turn.
                effects.push(AgentEffect::RevokeShare {
                    thread: key.thread,
                    kind: Some(key.kind),
                    target: key.target,
                    token: Some(req_id),
                });
            }
        }

        if is_disconnected {
            self.take_pending_question(true);
            self.submitted = None;
            self.unsent_attach = None;
            self.pending_clipboard_allowance.clear();
            self.pending_visual_allowance.clear();
            self.pending_use_allowance.clear();
            self.orphaned_allowances.clear();
            if let Some(pending) = self.pending_new_thread_shares.take() {
                effects.push(AgentEffect::RevokeShare {
                    thread: pending.pending_key,
                    kind: None,
                    target: None,
                    token: None,
                });
            }
            for (key, token) in std::mem::take(&mut self.pending_once_sends) {
                if token.is_some()
                    || (!self.state.has_allowance(&key.thread, &key.kind, key.target.as_deref())
                        && !self.has_allowance_holder(&key))
                {
                    effects.push(AgentEffect::RevokeShare {
                        thread: key.thread,
                        kind: Some(key.kind),
                        target: key.target,
                        token,
                    });
                }
            }
            let pending: Vec<_> = self.pending_share_answers.drain().collect();
            for (req_id, (key, is_allowance)) in pending {
                self.release_failed_share_card(&key, &req_id, is_allowance, true, &mut effects);
            }
        }
        if is_error {
            if let Some(req_id) = error_request.as_deref() {
                // Correlate request-scoped errors to their share card rather than revoking unsent composer shares.
                if let Some((key, is_allowance)) = self.pending_share_answers.remove(req_id) {
                    let should_cleanup = error_code.as_deref() != Some("not-shared");
                    self.release_failed_share_card(&key, req_id, is_allowance, should_cleanup, &mut effects);
                }
            } else {
                self.revoke_unsent_shares(&mut effects);
            }
        }

        if is_sent {
            self.pending_once_sends.clear();
            self.unsent_attach = None;
            if let Some(pending) = self.pending_new_thread_shares.take()
                && let Some(thread) = self.state.thread.clone()
            {
                let mut any_bind = false;
                for (kind, target, is_allowance) in pending.grants {
                    if matches!(kind.as_str(), "use_window" | "use_display") {
                        any_bind = true;
                    }
                    if is_allowance {
                        any_bind = true;
                        let key = AllowanceKey {
                            thread: thread.clone(),
                            kind: kind.clone(),
                            target: target.clone(),
                        };
                        self.add_allowance_holder(key, AllowanceHolder::Composer);
                        if kind == "clipboard" {
                            if !self.state.has_clipboard_allowance(&thread) {
                                self.pending_clipboard_allowance.insert(thread.clone());
                            }
                        } else if let Some(t) = target.clone()
                            && let Some(parsed) = VisualShareTarget::from_kind_target(&kind, t)
                            && !self.state.has_allowance(&thread, parsed.kind(), Some(parsed.target()))
                        {
                            self.pending_visual_allowance.insert(thread.clone(), parsed);
                        } else if let Some(t) = target
                            && let Some(parsed) = VisualShareTarget::from_use_kind_target(&kind, t)
                            && !self
                                .state
                                .has_allowance(&thread, parsed.use_kind(), Some(parsed.target()))
                        {
                            self.pending_use_allowance.insert(thread.clone(), parsed);
                        }
                    }
                }
                if any_bind {
                    effects.push(AgentEffect::BindShare {
                        from: pending.pending_key,
                        thread,
                    });
                }
            }
            if let Some((key, submitted_text)) = self.submitted.take() {
                let new_key = draft_key(&self.state);
                let open_input = self.drawer_up.then_some(self.current_draft.as_str());
                if let Some(next) =
                    reconcile_draft_on_sent(&mut self.drafts, &key, &new_key, &submitted_text, open_input)
                {
                    if self.dismissed.as_deref().is_some_and(|closed| closed != next) {
                        self.dismissed = None;
                    }
                    self.current_draft = next.clone();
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
        self.mark_thread_in_front_seen(&mut effects);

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
                let draft = self.drafts.get(&draft_key(&self.state)).cloned().unwrap_or_default();
                self.current_draft = draft.clone();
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
                if let Some(pq) = &mut self.pending_question {
                    let req_id = pq.request_id.clone();
                    let active_qid = self
                        .state
                        .turns
                        .iter()
                        .flat_map(|t| t.requests.iter())
                        .find(|r| r.id == req_id)
                        .and_then(|r| r.questions.get(pq.question_index))
                        .map(|q| q.id.clone());
                    self.current_draft = text.clone();
                    if let Some(qid) = active_qid {
                        pq.drafts.entry(qid).or_default().custom = text;
                    }
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                    return effects;
                }
                let text_changed = text != self.current_draft;
                self.current_draft = text.clone();
                if self.dismissed.as_deref().is_some_and(|closed| closed != text) {
                    self.dismissed = None;
                }
                if !self.state.list_view {
                    if text_changed && self.said_of.as_deref() != Some(text.as_str()) {
                        self.said_of = None;
                        self.state.error = None;
                    }
                    let key = draft_key(&self.state);
                    if text.trim().is_empty() || slash::is_drawer_command(&text) {
                        self.drafts.remove(&key);
                    } else {
                        self.drafts.insert(key, text);
                    }
                }
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::ProjectNameChanged(name) => {
                let changed = name != self.project.name;
                self.project.name = name.clone();
                if changed {
                    self.project.error = None;
                    self.state.error = None;
                }
                if let Some(place) = self.project.place.clone() {
                    let offered = join_project_place(&place, &name);
                    if self.project.folder != offered {
                        self.project.folder = offered.clone();
                        effects.push(AgentEffect::SetProjectFolderText(offered));
                    }
                }
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::ProjectFolderChanged(folder) => {
                let changed = folder != self.project.folder;
                self.project.folder = folder.clone();
                if changed {
                    self.project.error = None;
                    self.state.error = None;
                }
                if let Some(place) = self.project.place.as_deref() {
                    let offered = join_project_place(place, &self.project.name);
                    if folder != offered {
                        self.project.place = None;
                    }
                }
                effects.push(AgentEffect::NotifyDrawer);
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
                self.highlight = at;
                if let Some(menu) = self.menu() {
                    self.take(&menu, &mut effects);
                }
                if !effects.iter().any(|e| matches!(e, AgentEffect::Focus(_))) {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            AgentIntent::HoverMenuRow(at) => {
                if self.highlight != at {
                    self.highlight = at;
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::StepMenu(by) => {
                if let Some(menu) = self.menu() {
                    let rows = menu.items.len() as isize;
                    if rows > 0 {
                        self.highlight = (self.highlight as isize + by).rem_euclid(rows) as usize;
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
                        self.provider = Some(menu.rail[(at + by).rem_euclid(rows) as usize].id.clone());
                        self.reconcile_ui(&mut effects);
                        effects.push(AgentEffect::NotifyDrawer);
                    }
                }
            }
            AgentIntent::SelectProvider(provider) => {
                self.provider = Some(provider);
                self.reconcile_ui(&mut effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::Dismiss => {
                if self.share_menu.is_some() {
                    self.share_menu = None;
                    self.visual_picker_target = None;
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if self.confirm_delete {
                    self.apply_action(ThreadAction::CancelDelete, &mut effects);
                } else if self.project_form_open() {
                    self.apply_action(ThreadAction::CancelMakeProject, &mut effects);
                } else if self.menu().is_some() {
                    self.dismissed = Some(self.current_draft.clone());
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
            AgentIntent::AskToggleCollapsed => {
                if let Some(pq) = &mut self.pending_question {
                    pq.collapsed = !pq.collapsed;
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                } else if let Some(head_id) = self.active_ask_queue().into_iter().next().map(|a| a.id().to_string()) {
                    if self.collapsed_ask_id.as_deref() == Some(head_id.as_str()) {
                        self.collapsed_ask_id = None;
                    } else {
                        self.collapsed_ask_id = Some(head_id);
                    }
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::QuestionDismiss { request } => {
                self.answer_request(request, "no".into(), &mut effects);
                self.sync_pending_question(&mut effects);
            }
            AgentIntent::AnswerShare { request, answer } => {
                self.answer_share(request, answer, &mut effects);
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
                if let Some(req_id) = request.as_deref() {
                    let removed = self.pending_share_answers.remove(req_id);
                    let card_key = removed.map(|(k, _)| k).or_else(|| {
                        thread.as_ref().map(|tid| AllowanceKey {
                            thread: tid.clone(),
                            kind: kind.clone().unwrap_or_else(|| "clipboard".to_string()),
                            target: target.clone(),
                        })
                    });
                    if let Some(key) = card_key {
                        self.remove_allowance_holder(&key, &AllowanceHolder::Card(req_id.to_string()));
                        if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                            effects.push(AgentEffect::RevokeShare {
                                thread: key.thread,
                                kind: Some(key.kind),
                                target: key.target,
                                token: None,
                            });
                        }
                    }
                } else {
                    if let Some(pending) = self.pending_new_thread_shares.take() {
                        effects.push(AgentEffect::RevokeShare {
                            thread: pending.pending_key,
                            kind: None,
                            target: None,
                            token: None,
                        });
                    }
                    let failed_tid = thread.as_deref().or(self.state.thread.as_deref()).map(str::to_string);
                    if let Some(tid) = failed_tid {
                        let affects_clip = kind.is_none() || kind.as_deref() == Some("clipboard");
                        let affects_vis = kind.is_none() || matches!(kind.as_deref(), Some("window" | "display"));
                        let affects_use =
                            kind.is_none() || matches!(kind.as_deref(), Some("use_window" | "use_display"));
                        if affects_clip {
                            let was_pending = self.pending_clipboard_allowance.remove(&tid);
                            self.clipboard_attach_on_next_send.remove(&tid);
                            if was_pending {
                                let key = AllowanceKey::clipboard(tid.clone());
                                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                                    effects.push(AgentEffect::RevokeShare {
                                        thread: key.thread,
                                        kind: Some(key.kind),
                                        target: key.target,
                                        token: None,
                                    });
                                }
                            }
                        }
                        if affects_vis {
                            let matches_pending = self.pending_visual_allowance.get(&tid).is_some_and(|pending| {
                                kind.as_deref().is_none_or(|k| k == pending.kind())
                                    && target.as_deref().is_none_or(|t| t == pending.target())
                            });
                            if matches_pending && let Some(pending_target) = self.pending_visual_allowance.remove(&tid)
                            {
                                let key = AllowanceKey::visual(tid.clone(), &pending_target);
                                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                                    effects.push(AgentEffect::RevokeShare {
                                        thread: key.thread,
                                        kind: Some(key.kind),
                                        target: key.target,
                                        token: None,
                                    });
                                }
                            }
                            self.visual_attach_on_next_send.remove(&tid);
                        }
                        if affects_use {
                            let matches_pending = self.pending_use_allowance.get(&tid).is_some_and(|pending| {
                                kind.as_deref().is_none_or(|k| k == pending.use_kind())
                                    && target.as_deref().is_none_or(|t| t == pending.target())
                            });
                            if matches_pending && let Some(pending_target) = self.pending_use_allowance.remove(&tid) {
                                let key = AllowanceKey::use_target(tid.clone(), &pending_target);
                                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                                if !self.has_allowance_holder(&key) && self.orphaned_allowances.remove(&key) {
                                    effects.push(AgentEffect::RevokeShare {
                                        thread: key.thread,
                                        kind: Some(key.kind),
                                        target: key.target,
                                        token: None,
                                    });
                                }
                            }
                            self.use_attach_on_next_send.remove(&tid);
                        }
                        self.pending_once_sends.retain(|(k, _)| {
                            !(k.thread == tid
                                && kind.as_deref().is_none_or(|kd| kd == k.kind)
                                && target.as_deref().is_none_or(|t| Some(t) == k.target.as_deref()))
                        });
                    } else {
                        self.pending_once_sends.clear();
                    }
                }
                self.state.share_grant_failed(request.as_deref(), message);
                if request.is_none() {
                    self.on_agent_error();
                }
                if self.drawer_up {
                    effects.push(AgentEffect::SyncAgentView);
                    effects.push(AgentEffect::NotifyDrawer);
                }
            }
            AgentIntent::SendNotSent { message } => {
                // Keep `hands_stopped` true so the retry resumes Fulcrum before sending.
                self.state.hands_stopped = true;
                self.submitted = None;
                self.restore_unsent_picks();
                self.revoke_unsent_shares(&mut effects);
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
                self.picker_open = true;
                self.share_menu = None;
                self.visual_picker_target = None;
                self.ask_for_picker(&mut effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            AgentIntent::PickerClosed => {
                self.picker_open = false;
                if self.state.modes_error.is_some() || self.state.models.is_empty() || self.state.modes.is_empty() {
                    self.asked_offer = false;
                }
                if self.state.instances.is_empty() {
                    self.asked_instances = false;
                }
                self.asked_instance_offers
                    .retain(|id| self.state.instance_offers.contains_key(id));
                self.asked_efforts.retain(|m| self.state.efforts.contains_key(m));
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
        self.mark_thread_in_front_seen(&mut effects);
        effects
    }

    fn end_thread(&mut self, thread: String, delete: bool, effects: &mut Vec<AgentEffect>) {
        let in_front = self.state.thread.as_deref() == Some(thread.as_str());
        if !self.state.configured || (delete && in_front && self.state.can_stop()) {
            return;
        }
        // Only the thread in front waits on Lever's answer to be shown.
        if in_front {
            self.state.loading = true;
        }
        self.state.error = None;
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Lifecycle {
            thread,
            delete,
        }));
    }

    fn forget_ended_thread(&mut self, thread: &str, effects: &mut Vec<AgentEffect>) {
        self.drafts.remove(thread);
        self.pending_once_clipboard.remove(thread);
        self.pending_once_visual.remove(thread);
        self.pending_once_use.remove(thread);
        self.pending_clipboard_allowance.remove(thread);
        self.pending_visual_allowance.remove(thread);
        self.pending_use_allowance.remove(thread);
        self.clipboard_attach_on_next_send.remove(thread);
        self.visual_attach_on_next_send.remove(thread);
        self.use_attach_on_next_send.remove(thread);
        self.allowance_holders.retain(|key, _| key.thread != thread);
        self.orphaned_allowances.retain(|key| key.thread != thread);
        effects.push(AgentEffect::RevokeShare {
            thread: thread.to_string(),
            kind: None,
            target: None,
            token: None,
        });
    }

    /// Tells Lever the person has looked at the thread in front, once, when
    /// the drawer shows it and it is unread. A thread the person marked
    /// unread while it was in front stays so until they leave it.
    fn mark_thread_in_front_seen(&mut self, effects: &mut Vec<AgentEffect>) {
        let unread =
            |id: &str, threads: &[super::types::ThreadSummary]| threads.iter().any(|t| t.thread == id && t.unread);
        if let Some(sent) = self.seen_sent.as_deref()
            && !unread(sent, &self.state.threads)
        {
            self.seen_sent = None;
        }
        if !self.drawer_up || !self.state.configured || !self.state.connected {
            return;
        }
        let Some(thread) = self.looked_at().map(str::to_string) else {
            return;
        };
        if !unread(&thread, &self.state.threads) || self.seen_sent.as_deref() == Some(thread.as_str()) {
            return;
        }
        self.seen_sent = Some(thread.clone());
        effects.push(AgentEffect::SendLeverCommand(AgentCommand::MarkUnread {
            thread,
            unread: false,
        }));
    }

    /// The thread the person is looking at: the one in front, once Lever
    /// has given it. A thread still being opened has not been shown, one
    /// that could not be opened never is, and one the person marked unread
    /// while it was in front stays unread until they leave it.
    fn looked_at(&self) -> Option<&str> {
        let thread = self.state.thread.as_deref()?;
        // The question before a delete takes the thread's place on screen.
        (!self.state.list_view
            && !self.confirm_delete
            && self.opened.as_deref() == Some(thread)
            && self.kept_unread.as_deref() != Some(thread))
        .then_some(thread)
    }

    fn set_composer_text(&mut self, text: impl Into<String>, effects: &mut Vec<AgentEffect>) {
        let text = text.into();
        self.current_draft = text.clone();
        if self.dismissed.as_deref().is_some_and(|closed| closed != text) {
            self.dismissed = None;
        }
        if !self.state.list_view {
            let key = draft_key(&self.state);
            if text.trim().is_empty() || slash::is_drawer_command(&text) {
                self.drafts.remove(&key);
            } else {
                self.drafts.insert(key, text.clone());
            }
        }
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

    fn on_dirs_listed(&mut self, listing: DirListing) -> bool {
        self.project.browse_loading = false;
        self.project.browse_home = Some(listing.home);
        if self.project.making && self.project.browse_open {
            self.project.browse_dir = Some(listing.path);
            self.project.browse_parent = listing.parent;
            self.project.browse_entries = listing.entries;
            self.project.error = None;
            true
        } else {
            false
        }
    }

    fn on_agent_error(&mut self) -> bool {
        if self.project.browse_loading {
            self.project.browse_loading = false;
            if self.project.browse_dir.is_none() {
                self.project.browse_open = false;
            }
            true
        } else {
            false
        }
    }

    /// Asks Lever for what the open picker lists and does not have yet:
    /// what the harness offers, and the effort levels of the thread's
    /// Model. Each is asked for once.
    fn ask_for_picker(&mut self, effects: &mut Vec<AgentEffect>) {
        if !(self.state.configured && self.state.connected && !self.state.no_harness) {
            return;
        }
        if !self.asked_instances && self.state.instances.is_empty() {
            self.asked_instances = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchInstances));
        }
        if !self.asked_offer && !self.state.offer_known {
            self.asked_offer = true;
            if self.state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    instance: self.state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }
        let active = self.state.active_instance().map(str::to_string);
        let extra_instances: Vec<String> = self
            .state
            .enabled_instances()
            .into_iter()
            .map(|i| i.config.id.clone())
            .filter(|id| {
                Some(id.as_str()) != active.as_deref()
                    && !self.state.instance_offers.contains_key(id)
                    && !self.asked_instance_offers.contains(id)
            })
            .collect();
        for inst_id in extra_instances {
            self.asked_instance_offers.insert(inst_id.clone());
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                instance: Some(inst_id),
                refresh: false,
            }));
        }
        if let Some(model) = self.state.shown_model()
            && !self.state.efforts.contains_key(&model)
            && self.asked_efforts.insert(model.clone())
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                instance: self.state.active_instance().map(str::to_string),
                model,
            }));
        }
    }

    fn reconcile_ui(&mut self, effects: &mut Vec<AgentEffect>) {
        let needs_choice = self.state.needs_first_run_card();
        if self.was_choosing && !needs_choice {
            self.was_choosing = false;
            if !self.state.list_view {
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            effects.push(AgentEffect::AgentKeyboard(true));
        } else if !self.was_choosing && needs_choice {
            self.was_choosing = true;
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
        }

        if let Some(model) = self.effort_after.clone() {
            if self.state.error.is_some() {
                self.effort_after = None;
            } else if self.state.shown_model().as_deref() == Some(model.as_str())
                && let Some(levels) = self.state.efforts.get(&model)
            {
                let has_levels = !levels.is_empty();
                self.effort_after = None;
                if has_levels && self.current_draft.is_empty() && !self.state.mode_locked() {
                    self.set_composer_text("/effort ", effects);
                }
            }
        }

        if self.seen_catalog_epoch != self.state.catalog_epoch {
            self.seen_catalog_epoch = self.state.catalog_epoch;
            self.asked_offer = false;
            self.asked_instance_offers.clear();
            if self.state.instances.is_empty() {
                self.asked_instances = false;
            }
            self.asked_efforts.clear();
            self.asked_commands = None;
            self.asked_home = false;
        }

        // Fetch one `ListDirs` per connection so Lever reports `home` for `~` path formatting.
        if self.state.configured && self.state.connected && !self.asked_home && self.project.browse_home.is_none() {
            self.asked_home = true;
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs { path: None }));
        }

        let menu = self.menu();
        let menu_kind = menu.as_ref().map(|m| m.kind);
        if self.last_menu_kind != menu_kind {
            if self.last_menu_kind == Some(MenuKind::Models) {
                self.provider = None;
            }
            if should_reset_offer_on_menu_close(self.last_menu_kind, &self.state) {
                self.asked_offer = false;
            }
            if self.last_menu_kind == Some(MenuKind::Efforts) {
                self.asked_efforts.retain(|m| self.state.efforts.contains_key(m));
            }
            if self.last_menu_kind == Some(MenuKind::Commands) && self.state.harness_commands().is_empty() {
                self.asked_commands = None;
            }
            self.last_menu_kind = menu_kind;
        }

        let list_for = menu
            .as_ref()
            .map(|menu| list_for_key(menu, &self.current_draft))
            .unwrap_or_default();
        if list_for != self.list_for {
            self.highlight = menu.as_ref().map(Menu::start).unwrap_or(0);
            self.list_for = list_for;
        }

        // Prefetch models only when a harness is already running so human model names load without cold-starting it.
        if self.state.configured
            && !self.asked_offer
            && self.state.connected
            && self.state.harness_started
            && !self.state.offer_known
        {
            self.asked_offer = true;
            if self.state.ask_offer() {
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                    instance: self.state.active_instance().map(str::to_string),
                    refresh: false,
                }));
            }
        }

        // Re-check picker fetches while open as offers and models arrive asynchronously.
        if self.picker_open {
            self.ask_for_picker(effects);
        }

        if let Some(menu) = &menu
            && self.state.configured
        {
            match &menu.wants {
                Some(Wants::Offer) if !self.asked_offer => {
                    self.asked_offer = true;
                    if self.state.ask_offer() {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchModes {
                            instance: self.state.active_instance().map(str::to_string),
                            refresh: false,
                        }));
                    }
                }
                Some(Wants::Efforts(model)) if self.asked_efforts.insert(model.clone()) => {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                        instance: self.state.active_instance().map(str::to_string),
                        model: model.clone(),
                    }));
                }
                _ => {}
            }
            if menu.kind == MenuKind::Commands
                && self.state.connected
                && !self.state.no_harness
                && self.asked_commands.as_ref() != Some(&self.state.thread)
            {
                self.asked_commands = Some(self.state.thread.clone());
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchCommands {
                    thread: self.state.thread.clone(),
                    instance: self
                        .state
                        .thread
                        .is_none()
                        .then(|| self.state.active_instance().map(str::to_string))
                        .flatten(),
                }));
            }
        }

        let list_open = menu.is_some();
        let rail_open = menu.as_ref().is_some_and(|m| !m.rail.is_empty());
        effects.push(AgentEffect::SyncComposerMenu { list_open, rail_open });
    }

    fn apply_desktop_snapshot(&mut self, snapshot: Snapshot, displays: Vec<String>) -> bool {
        let mut changed = !self.desktop_known;
        self.desktop_known = true;
        if self.active_workspace != snapshot.workspace {
            self.active_workspace = snapshot.workspace;
            changed = true;
        }
        let next_windows: Vec<ShareableWindow> = snapshot
            .clients
            .iter()
            .filter(|c| !c.address.is_empty() && c.class != WINDOW_APP_ID)
            .map(|c| ShareableWindow {
                id: c.address.clone(),
                app_id: c.class.clone(),
                title: c.title.clone(),
                workspace: c.workspace.id,
                output: c.output.clone(),
            })
            .collect();
        let mut next_displays = Vec::new();
        for d in displays {
            if !d.trim().is_empty() && !next_displays.contains(&d) {
                next_displays.push(d);
            }
        }
        if !next_displays.is_empty() {
            self.displays_authoritative = true;
        } else if !self.displays_authoritative {
            for w in &next_windows {
                if !w.output.trim().is_empty() && !next_displays.contains(&w.output) {
                    next_displays.push(w.output.clone());
                }
            }
        }
        if self.shareable_windows != next_windows {
            self.shareable_windows = next_windows;
            changed = true;
        }
        if self.shareable_displays != next_displays {
            self.shareable_displays = next_displays;
            changed = true;
        }
        if !snapshot.active.address.is_empty() && snapshot.active.class != WINDOW_APP_ID {
            let next_active = Some(snapshot.active.address);
            if self.last_active_window != next_active {
                self.last_active_window = next_active;
                changed = true;
            }
        } else if let Some(id) = self.last_active_window.as_deref()
            && !self
                .shareable_windows
                .iter()
                .any(|w| w.id == id && w.workspace == self.active_workspace)
        {
            self.last_active_window = None;
            changed = true;
        }
        if self.prune_stale_visual_targets() {
            changed = true;
        }
        changed
    }

    fn apply_authoritative_displays(&mut self, displays: Vec<String>) -> bool {
        let mut changed = !self.desktop_known;
        self.desktop_known = true;
        self.displays_authoritative = true;
        let mut next_displays = Vec::new();
        for d in displays {
            if !d.trim().is_empty() && !next_displays.contains(&d) {
                next_displays.push(d);
            }
        }
        if self.shareable_displays != next_displays {
            self.shareable_displays = next_displays;
            changed = true;
        }
        if self.prune_stale_visual_targets() {
            changed = true;
        }
        changed
    }

    fn prune_stale_visual_targets(&mut self) -> bool {
        let mut changed = false;
        let live_windows: HashSet<&str> = self.shareable_windows.iter().map(|w| w.id.as_str()).collect();
        let live_displays: HashSet<&str> = self.shareable_displays.iter().map(String::as_str).collect();
        let is_live = |target: &VisualShareTarget| match target {
            VisualShareTarget::Window(id) => live_windows.contains(id.as_str()),
            VisualShareTarget::Display(name) => live_displays.contains(name.as_str()),
        };
        if let Some(target) = self.new_thread_visual.target()
            && !is_live(target)
        {
            self.new_thread_visual = VisualShareMode::Off;
            changed = true;
        }
        if let Some(target) = self.new_thread_use.target()
            && !is_live(target)
        {
            self.new_thread_use = VisualShareMode::Off;
            changed = true;
        }
        if let Some(target) = self.visual_picker_target.as_ref()
            && !is_live(target)
        {
            self.visual_picker_target = None;
            changed = true;
        }
        let before_once = self.pending_once_visual.len();
        self.pending_once_visual.retain(|_, target| is_live(target));
        if self.pending_once_visual.len() != before_once {
            changed = true;
        }
        let before_once_use = self.pending_once_use.len();
        self.pending_once_use.retain(|_, target| is_live(target));
        if self.pending_once_use.len() != before_once_use {
            changed = true;
        }
        let mut stale_pending_visual = Vec::new();
        self.pending_visual_allowance.retain(|tid, target| {
            let keep = is_live(target);
            if !keep {
                stale_pending_visual.push((tid.clone(), target.clone()));
            }
            keep
        });
        let mut stale_pending_use = Vec::new();
        self.pending_use_allowance.retain(|tid, target| {
            let keep = is_live(target);
            if !keep {
                stale_pending_use.push((tid.clone(), target.clone()));
            }
            keep
        });
        let before_attach = self.visual_attach_on_next_send.len();
        self.visual_attach_on_next_send.retain(|_, target| is_live(target));
        if self.visual_attach_on_next_send.len() != before_attach {
            changed = true;
        }
        let before_use_attach = self.use_attach_on_next_send.len();
        self.use_attach_on_next_send.retain(|_, target| is_live(target));
        if self.use_attach_on_next_send.len() != before_use_attach {
            changed = true;
        }
        if !stale_pending_visual.is_empty() {
            changed = true;
            for (tid, target) in stale_pending_visual {
                let key = AllowanceKey::visual(tid.clone(), &target);
                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                self.orphaned_allowances.remove(&key);
                if self.visual_attach_on_next_send.get(&tid) == Some(&target) {
                    self.visual_attach_on_next_send.remove(&tid);
                }
            }
        }
        if !stale_pending_use.is_empty() {
            changed = true;
            for (tid, target) in stale_pending_use {
                let key = AllowanceKey::use_target(tid.clone(), &target);
                self.remove_allowance_holder(&key, &AllowanceHolder::Composer);
                self.orphaned_allowances.remove(&key);
                if self.use_attach_on_next_send.get(&tid) == Some(&target) {
                    self.use_attach_on_next_send.remove(&tid);
                }
            }
        }
        changed
    }
}

/// The key a thread's unsent words are kept under: its ID, or nothing for
/// the thread that has not begun.
pub(crate) fn draft_key(state: &AgentState) -> String {
    state.thread.clone().unwrap_or_default()
}

/// Reconciles `drafts` when Lever acknowledges `Sent` for
/// `(submitted_key, submitted_text)`.
pub(crate) fn reconcile_draft_on_sent(
    drafts: &mut HashMap<String, String>,
    submitted_key: &str,
    new_thread_key: &str,
    submitted_text: &str,
    open_input: Option<&str>,
) -> Option<String> {
    let store = |drafts: &mut HashMap<String, String>, key: &str, text: &str| {
        if text.trim().is_empty() || slash::is_drawer_command(text) {
            drafts.remove(key);
        } else {
            drafts.insert(key.to_string(), text.to_string());
        }
    };
    match open_input {
        Some(current) => {
            if let Some(next) = draft_after_send(current, submitted_text) {
                drafts.remove(submitted_key);
                store(drafts, new_thread_key, &next);
                Some(next)
            } else {
                if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                }
                store(drafts, new_thread_key, current);
                None
            }
        }
        None => {
            let stored = drafts.get(submitted_key).cloned();
            if let Some(stored) = stored {
                if let Some(next) = draft_after_send(&stored, submitted_text) {
                    drafts.remove(submitted_key);
                    store(drafts, new_thread_key, &next);
                } else if submitted_key != new_thread_key {
                    drafts.remove(submitted_key);
                    store(drafts, new_thread_key, &stored);
                }
            }
            None
        }
    }
}

/// Whether closing `closed` should reset `asked_offer`.
pub(crate) fn should_reset_offer_on_menu_close(closed: Option<MenuKind>, state: &AgentState) -> bool {
    if closed == Some(MenuKind::Models) {
        return true;
    }
    matches!(
        closed,
        Some(MenuKind::Modes | MenuKind::DefaultModes | MenuKind::Efforts)
    ) && (state.modes_error.is_some() || state.models.is_empty() || state.modes.is_empty())
}

/// Identity key for the open slash menu used to reset highlight to `menu.start()`.
pub(crate) fn list_for_key(menu: &Menu, draft: &str) -> String {
    let named = match slash::typed(draft) {
        slash::Typed::Name(query) => query.to_string(),
        slash::Typed::Command { arg, .. } => arg.to_string(),
        slash::Typed::Words => String::new(),
    };
    format!("{:?}|{named}|{:?}|{}", menu.kind, menu.provider, menu.items.is_empty())
}

/// Joins a base place (`~/Projects`, `~/Code`, `/home/crowbar`, etc.) with a project name when given.
pub(crate) fn join_project_place(place: &str, name: &str) -> String {
    let base = place.trim_start().trim_end_matches('/');
    let base = if base.trim().is_empty() { "/" } else { base };
    let trimmed = name.trim();
    if trimmed.is_empty() {
        base.to_string()
    } else if base == "/" {
        format!("/{trimmed}")
    } else {
        format!("{base}/{trimmed}")
    }
}

/// Normalizes a folder input for `list-dirs` browsing while preserving trailing spaces.
pub(crate) fn browse_start_path(folder: &str) -> Option<String> {
    (!folder.trim().is_empty()).then(|| folder.trim_start().to_string())
}

/// Validated `(name, place, path)` arguments for Lever's `make-project` command.
pub(crate) type ProjectFormResult = Result<(Option<String>, Option<String>, Option<String>), String>;

/// Validates the inline "Make this a project" form and returns `(name, place, path)` for Lever.
pub(crate) fn validate_project_form(name: &str, folder: &str, place: Option<&str>) -> ProjectFormResult {
    let name = name.trim();
    if let Some(place) = place {
        if name.is_empty() {
            return Err("Enter a project name.".into());
        }
        if name == "."
            || name == ".."
            || name.contains('/')
            || name.contains('\\')
            || name.chars().any(char::is_control)
        {
            return Err("Project name must be a single folder name.".into());
        }
        let place_arg = (place != "~/Projects").then(|| place.to_string());
        return Ok((Some(name.to_string()), place_arg, None));
    }
    let folder = folder.trim_start();
    if folder.trim().is_empty() {
        return Err("Enter or choose a folder.".into());
    }
    if folder.chars().any(char::is_control) {
        return Err("Folder path contains an invalid character.".into());
    }
    if !folder.starts_with('/') && folder.trim() != "~" && !folder.starts_with("~/") {
        return Err("Enter an absolute folder path or start with ~/.".into());
    }
    Ok((None, None, Some(folder.to_string())))
}

/// Formats an absolute path using `~` only when Lever has supplied the person's
/// actual home directory.
pub(crate) fn display_folder_path(path: &str, known_home: Option<&str>) -> String {
    if let Some(home) = known_home.map(|h| h.trim_end_matches('/')).filter(|h| !h.is_empty()) {
        if path == home {
            return "~".into();
        }
        if let Some(rest) = path.strip_prefix(home).and_then(|r| r.strip_prefix('/')) {
            return format!("~/{rest}");
        }
    }
    path.to_string()
}
