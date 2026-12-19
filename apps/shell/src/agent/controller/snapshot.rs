// SPDX-License-Identifier: MIT
use std::collections::HashSet;

use super::*;
use crate::agent::types::ListSnapshot;

/// Narrow read-only projection of [`AgentController`] for one `AgentSurface`
/// render pass, omitting saved drafts, in-flight submission tracking, and
/// slash-menu fetch guards.
#[derive(Clone, Debug)]
pub(crate) struct AgentRenderSnapshot {
    pub(crate) state: AgentState,
    pub(crate) fork_folders: Option<ForkFolders>,
    pub(crate) forking: bool,
    pub(crate) place: Option<ReadingPlace>,
    pub(crate) back_from_request: bool,
    pub(crate) parent_place: Option<ReadingPlace>,
    pub(crate) review_parent: Option<std::sync::Arc<AgentState>>,
    pub(crate) review_evidence: Option<std::sync::Arc<crowbar_protocol::lever::ReviewEvidence>>,
    pub(crate) review_details: bool,
    pub(crate) confirm_promotion: bool,
    pub(crate) checking_review: bool,
    pub(crate) recheck: bool,
    pub(crate) unedited_recheck: bool,
    pub(crate) draft: String,
    pub(crate) checking_start: bool,
    pub(crate) checking_receipt: bool,
    pub(crate) can_change_destination: bool,
    pub(crate) staged_quotes: Vec<StagedQuote>,
    /// How many staged quotes the person just removed and can put back.
    pub(crate) removed_quotes: usize,
    pub(crate) staged_images: Vec<StagedImage>,
    pub(crate) staged_documents: Vec<StagedDocument>,
    pub(crate) staged_delegate: Option<crowbar_protocol::lever::TurnDelegate>,
    pub(crate) attachment_notice: Option<String>,
    pub(crate) draft_threads: HashSet<String>,
    pub(crate) unsent_threads: Vec<UnsentThreadDraft>,
    pub(crate) active_unsent: Option<String>,
    pub(crate) focused_project: Option<String>,
    pub(crate) selected_thread: Option<String>,
    pub(crate) menu: Option<Menu>,
    pub(crate) list_snapshot: Option<ListSnapshot>,
    pub(crate) highlight: usize,
    pub(crate) confirm_delete: bool,
    /// The thread the delete question is about, when it is not the one in
    /// front.
    pub(crate) delete_target: Option<String>,
    /// The thread the person is looking at: the one in front, once Lever
    /// has given it, unless they marked it unread while it was in front. Its
    /// row shows it read whatever the list says.
    pub(crate) looked_at: Option<String>,
    pub(crate) project: ProjectFormState,
    pub(crate) project_form_open: bool,
    pub(crate) expanded_acts: HashSet<String>,
    pub(crate) whole_acts: HashSet<String>,
    pub(crate) expanded_bursts: HashSet<String>,
    pub(crate) collapsed_bursts: HashSet<String>,
    pub(crate) expanded_thoughts: HashSet<String>,
    pub(crate) expanded_context: HashSet<u64>,
    pub(crate) opened_turns: HashSet<u64>,
    pub(crate) changes: Option<OpenChanges>,
    pub(crate) open_subagent: Option<String>,
    pub(crate) collapsed_live_footers: HashSet<u64>,
    pub(crate) side_choices: Option<usize>,
    pub(crate) waits_folded: bool,
    pub(crate) header_menu: bool,
    pub(crate) clipboard_share: ClipboardShareMode,
    pub(crate) visual_share: VisualShareMode,
    /// All active visual (`window` or `display`) Allowances held by the current
    /// thread (including any in-flight composer grant before `SharesChanged`).
    pub(crate) visual_allowances: Vec<VisualShareTarget>,
    /// Staged or active use (`use_window` or `use_display`) share for the current thread.
    pub(crate) use_share: VisualShareMode,
    /// All active use (`use_window` or `use_display`) Allowances held by the current
    /// thread (including any in-flight composer grant before `SharesChanged`).
    pub(crate) use_allowances: Vec<VisualShareTarget>,
    /// All live turn-scoped (`once`) use shares held in Fulcrum for the current thread.
    pub(crate) live_turn_uses: Vec<VisualShareTarget>,
    /// Unsent staged `Once` use share for the next message, visible even when
    /// the thread already holds a use Allowance on another target.
    pub(crate) staged_once_use: Option<VisualShareTarget>,
    pub(crate) share_menu: Option<ShareMenuKind>,
    pub(crate) visual_picker_target: Option<VisualShareTarget>,
    pub(crate) shareable_windows: Vec<ShareableWindow>,
    pub(crate) shareable_displays: Vec<String>,
    pub(crate) active_window_id: Option<String>,
    pub(crate) active_workspace: i32,
    pub(crate) pending_question: Option<PendingQuestionSnapshot>,
    pub(crate) pending_ask: Option<PendingAskSnapshot>,
}

impl AgentController {
    pub(crate) fn fork_folders_open(&self) -> bool {
        self.in_hand.forks.folders_for(&self.state).is_some()
    }

    pub(crate) fn header_menu_open(&self) -> bool {
        self.unfolded.header_menu
    }

    pub(crate) fn forking(&self) -> bool {
        self.in_hand.forks.pending()
    }

    /// Builds a narrow read-only snapshot for a single `AgentSurface::render`
    /// frame without cloning saved drafts, submission tracking, or fetch guards.
    pub(crate) fn render_snapshot(&self) -> AgentRenderSnapshot {
        let menu = self.menu();
        let list_snapshot = self.slash_menu.list_snapshot(menu.as_ref());
        let pending_question = self.asks.pending_question_snapshot(&self.state);
        let pending_ask = self.asks.pending_ask_snapshot(&self.state, pending_question.as_ref());
        let review_parent = self.in_hand.review.parent(&self.state);
        let recheck = self.state.thread().and_then(|id| self.composer.rechecks.get(id));
        let mut unsent_threads = self.composer.unsent_threads.clone();
        for draft in &mut unsent_threads {
            let folder = draft.project.as_ref().map(|p| p.primary.as_str());
            self.state.draft_labels(
                draft.project.as_ref().map(|p| &p.start),
                folder == self.state.cwd(),
                draft.inherited_instance,
                &mut draft.instance,
                &mut draft.model,
            );
        }
        AgentRenderSnapshot {
            state: self.state.clone(),
            fork_folders: self.in_hand.forks.folders_for(&self.state).cloned(),
            forking: self.forking(),
            place: self.in_hand.place(&self.state),
            back_from_request: self.in_hand.before_request.is_some(),
            parent_place: review_parent.as_deref().and_then(|p| self.in_hand.place(p)),
            review_parent,
            review_evidence: self.in_hand.review.evidence.clone(),
            review_details: self.in_hand.review.details,
            confirm_promotion: self.confirm_promotion(),
            recheck: recheck.is_some(),
            unedited_recheck: recheck.is_some_and(|draft| draft.original == self.composer.current_draft),
            checking_review: self.in_hand.review.checking,
            draft: self.composer.current_draft.clone(),
            checking_start: self.checking_start(),
            checking_receipt: self.composer.checking_receipt,
            can_change_destination: self.can_change_destination(),
            staged_quotes: self.composer.current_quotes(&self.state),
            removed_quotes: self.composer.removed_quotes(&self.state),
            staged_images: self.composer.current_images(&self.state),
            staged_documents: self.composer.current_documents(&self.state),
            staged_delegate: self.composer.current_delegate(&self.state),
            attachment_notice: if self.composer.save_failed {
                Some("Drafts could not be saved. Keep the shell open and check local storage.".into())
            } else {
                self.composer.attachment_notice.clone()
            },
            draft_threads: self.composer.draft_thread_ids(),
            unsent_threads,
            focused_project: self.in_hand.history.focused.clone(),
            selected_thread: match (self.state.list_view(), &self.in_hand.history.selected) {
                (true, Some(Selection::Thread(id))) => Some(id.clone()),
                (true, _) => None,
                _ => self.state.thread().map(str::to_owned),
            },
            active_unsent: match (self.state.list_view(), &self.in_hand.history.selected) {
                (true, Some(Selection::Draft(id))) => Some(id.clone()),
                _ => self.composer.active_unsent.clone(),
            },
            menu,
            list_snapshot,
            highlight: self.slash_menu.highlight,
            confirm_delete: self.in_hand.confirm_delete(),
            delete_target: self.in_hand.delete_target().cloned(),
            looked_at: self.in_hand.looked_at(&self.state).map(str::to_string),
            project: self.project.clone(),
            project_form_open: self.project_form_open(),
            expanded_acts: self.unfolded.expanded_acts.clone(),
            whole_acts: self.unfolded.whole_acts.clone(),
            expanded_bursts: self.unfolded.expanded_bursts.clone(),
            collapsed_bursts: self.unfolded.collapsed_bursts.clone(),
            expanded_thoughts: self.unfolded.expanded_thoughts.clone(),
            expanded_context: self.unfolded.expanded_context.clone(),
            opened_turns: self.unfolded.opened_turns.clone(),
            changes: self.unfolded.changes.clone(),
            open_subagent: self.unfolded.open_subagent.clone(),
            collapsed_live_footers: self.unfolded.collapsed_live_footers.clone(),
            side_choices: self.unfolded.side_choices,
            waits_folded: self.unfolded.waits_folded,
            header_menu: self.unfolded.header_menu,
            clipboard_share: self.current_clipboard_share(),
            visual_share: self.current_visual_share(),
            visual_allowances: self.active_visual_allowances(),
            use_share: self.current_use_share(),
            use_allowances: self.active_use_allowances(),
            live_turn_uses: self.active_live_turn_uses(),
            staged_once_use: self.staged_once_use(),
            share_menu: self.shares.share_menu(),
            visual_picker_target: self.shares.effective_visual_picker_target(&self.state, &self.desktop),
            shareable_windows: self.desktop.shareable_windows().to_vec(),
            shareable_displays: self.desktop.shareable_displays().to_vec(),
            active_window_id: self.desktop.last_active_window().cloned(),
            active_workspace: self.desktop.active_workspace(),
            pending_question,
            pending_ask,
        }
    }
}
