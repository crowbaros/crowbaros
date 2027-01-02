// SPDX-License-Identifier: MIT
use std::collections::{HashMap, HashSet};

use super::*;
use crate::agent::types::ListSnapshot;

/// Narrow read-only projection of [`AgentController`] for one `AgentSurface`
/// render pass, omitting saved drafts, in-flight submission tracking, and
/// slash-menu fetch guards.
#[derive(Clone, Debug)]
pub(crate) struct AgentRenderSnapshot {
    pub(crate) state: AgentState,
    pub(crate) undo: Option<&'static str>,
    pub(crate) folder_picker: Option<FolderPicker>,
    pub(crate) work_place: Option<WorkPlace>,
    pub(crate) fork_left_out: Option<String>,
    pub(crate) own_copy_facts: Option<String>,
    pub(crate) forking: bool,
    pub(crate) launch: Option<LaunchNotice>,
    pub(crate) place: Option<ReadingPlace>,
    pub(crate) back_from_visit: bool,
    pub(crate) goal_check: Option<String>,
    pub(crate) decision: Option<crowbar_protocol::lever::Decision>,
    pub(crate) back_from_list: bool,
    pub(crate) parent_place: Option<ReadingPlace>,
    pub(crate) parent_state: Option<std::sync::Arc<AgentState>>,
    pub(crate) task_evidence: Option<std::sync::Arc<crowbar_protocol::lever::DelegateEvidence>>,
    pub(crate) task_details: bool,
    pub(crate) repeat_assignment: Option<crowbar_protocol::lever::RecoverTasks>,
    pub(crate) asking_retry: Option<(u64, RetryChoice)>,
    pub(crate) retry_move: Option<crowbar_protocol::lever::RetryMove>,
    pub(crate) picking_retry: Option<u64>,
    pub(crate) recovering_group: Option<String>,
    pub(crate) confirm_promotion: bool,
    pub(crate) checking_evidence: bool,
    pub(crate) recheck: Option<child::RecheckState>,
    pub(crate) unedited_recheck: bool,
    pub(crate) draft: String,
    pub(crate) checking_start: bool,
    pub(crate) checking_commands: bool,
    pub(crate) checking_receipt: bool,
    pub(crate) retryable_receipt: Option<String>,
    pub(crate) receipt_elsewhere: bool,
    pub(crate) can_change_destination: bool,
    pub(crate) draft_recovery: Option<DraftRecovery>,
    pub(crate) staged_quotes: Vec<StagedQuote>,
    /// How many staged quotes the person just removed and can put back.
    pub(crate) removed_quotes: usize,
    pub(crate) staged_images: Vec<StagedImage>,
    pub(crate) staged_documents: Vec<StagedDocument>,
    pub(crate) staged_secrets: Vec<StagedSecret>,
    pub(crate) staged_delegate: Option<crowbar_protocol::lever::TurnDelegate>,
    pub(crate) staged_goal: Option<super::StagedGoal>,
    pub(crate) intake_progress: Option<&'static str>,
    pub(crate) attachment_notice: Option<String>,
    pub(crate) draft_save_failed: bool,
    pub(crate) draft_threads: HashSet<String>,
    pub(crate) stopping: HashSet<String>,
    pub(crate) conversation_draft: bool,
    pub(crate) unsent_threads: Vec<UnsentThreadDraft>,
    pub(crate) active_unsent: Option<String>,
    pub(crate) focused_project: Option<String>,
    pub(crate) selected_thread: Option<String>,
    pub(crate) menu: Option<std::sync::Arc<Menu>>,
    pub(crate) list_snapshot: Option<ListSnapshot>,
    pub(crate) highlight: usize,
    pub(crate) confirm_delete: bool,
    pub(crate) deleting_moved_archive: bool,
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
    pub(crate) whole_requests: HashSet<String>,
    pub(crate) expanded_bursts: HashSet<String>,
    pub(crate) collapsed_bursts: HashSet<String>,
    pub(crate) expanded_thoughts: HashSet<String>,
    pub(crate) open_briefs: HashMap<BriefPlace, bool>,
    pub(crate) expanded_context: HashSet<u64>,
    pub(crate) opened_turns: HashSet<u64>,
    pub(crate) changes: Option<OpenChanges>,
    pub(crate) open_subagent: Option<String>,
    pub(crate) subagent_draft: subagents::Draft,
    pub(crate) collapsed_live_footers: HashSet<u64>,
    pub(crate) collapsed_subagent_footers: HashSet<String>,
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
    pub(crate) pending_ask: Option<std::sync::Arc<PendingAskSnapshot>>,
}

impl AgentRenderSnapshot {
    /// The assignment a turn of the thread in front works on.
    pub(crate) fn assignment(&self, turn: u64) -> Option<&crowbar_protocol::lever::TaskSummary> {
        child::assignment(self.parent_state.as_deref(), &self.state, turn)
    }

    pub(crate) fn overlaps(&self) -> &[crowbar_protocol::lever::TaskOverlap] {
        child::task_in_front(self.parent_state.as_deref(), &self.state).map_or(&[], |task| task.overlaps.as_slice())
    }

    pub(crate) fn waits_for_delegates(&self) -> bool {
        child::waits_for_delegates(self.parent_state.as_deref(), &self.state)
    }

    pub(crate) fn answer_name(&self, turn: &crate::agent::Turn) -> &'static str {
        child::answer_name(
            self.parent_state.as_deref(),
            &self.state,
            self.task_evidence.as_deref(),
            turn,
        )
    }

    pub(crate) fn may_have_evidence(&self) -> bool {
        child::may_have_evidence(self.parent_state.as_deref(), &self.state)
    }

    pub(crate) fn destination_warning(&self) -> Option<&'static str> {
        if self.can_change_destination && self.state.connected() && self.project.received_projects {
            self.project.draft_blocker(&self.state)
        } else {
            None
        }
    }

    pub(crate) fn project_panel_error(&self) -> Option<&str> {
        let notes = self.project.notes().and_then(|notes| notes.error.as_deref());
        self.project.error.as_deref().or(notes).or_else(|| {
            self.state
                .error()
                .filter(|message| !self.state.showing_project_error() && self.destination_warning() != Some(*message))
        })
    }

    pub(crate) fn can_retry(&self, turn: u64) -> bool {
        self.state.retry_offer(turn).is_some()
            && !self.state.working()
            && self.send_blocker().is_none()
            && !self.confirm_promotion
            && self.pending_question.is_none()
            && self.pending_ask.is_none()
    }

    /// What a message held before its thread starts is waiting for.
    pub(crate) fn start_check(&self) -> &'static str {
        if self.state.cwd().is_some() {
            "Checking choices for this folder…"
        } else {
            "Checking access for this harness…"
        }
    }

    pub(crate) fn send_blocker(&self) -> Option<&'static str> {
        let state = &self.state;
        if !state.configured() || !state.connected() {
            Some("Waiting for the Agent to reconnect")
        } else if state.copy_removed() {
            Some(crowbar_protocol::lever::COPY_REMOVED)
        } else if state.stopping(&self.stopping) {
            Some("Wait for this turn to stop")
        } else if self
            .pending_ask
            .as_ref()
            .is_some_and(|ask| matches!(ask.kind, PendingAskKind::QuestionPrompt { .. }))
        {
            Some("Answer the question first")
        } else if state.sending() {
            Some("Sending message…")
        } else if (state.thread().is_none() || !self.receipt_elsewhere || self.staged_goal.is_some())
            && self.checking_receipt
        {
            Some("Checking whether Lever saved the message…")
        } else if (state.thread().is_none() || !self.receipt_elsewhere || self.staged_goal.is_some())
            && self.retryable_receipt.is_some()
        {
            Some("Check delivery before sending another message")
        } else if self.intake_progress.is_some() {
            self.intake_progress
        } else if self.staged_secrets.len() > crowbar_protocol::lever::MAX_SECRET_FIELDS {
            Some("Remove secrets until eight or fewer remain")
        } else if self.staged_secrets.iter().any(|secret| secret.missing) {
            Some("Add the missing secret again or remove it")
        } else if self.checking_commands {
            Some("Checking available commands…")
        } else if self.checking_start {
            Some(self.start_check())
        } else if state.loading() {
            Some("Loading the thread…")
        } else if !state.in_side()
            && let Some(problem) = self.project.draft_blocker(state)
        {
            Some(problem)
        } else if let Some(problem) = state.harness_settings_error() {
            Some(problem)
        } else if let Some(unusable) = state.fixed_harness_problem() {
            Some(unusable.fixed_harness_hint())
        } else if state.no_harness() {
            Some("Turn on a harness in Lever Settings")
        } else if state.needs_first_run_card() && state.sign_in_unknown() {
            Some("Choose Check harnesses in Lever Settings")
        } else if state.needs_first_run_card()
            && let Some(progress) = state.setup_progress()
        {
            Some(progress)
        } else if let Some(
            pending @ (crate::agent::InstanceUnusable::CheckingSignIn { .. }
            | crate::agent::InstanceUnusable::SignInUnknown { .. }),
        ) = state.instance_unusable()
        {
            Some(pending.fixed_harness_hint())
        } else if state.needs_model_choice() || state.no_models_available() {
            Some("Choose an available Model")
        } else if !state.can_send() {
            Some("Check the harness in Lever Settings")
        } else if state.awaiting_instance_access() {
            Some("Checking access for this harness…")
        } else if state.draft_problem().is_some() {
            Some("Check the choices for this folder")
        } else if state.side_draft().is_none()
            && (!state.destination_chosen() || state.offer_known())
            && !state.own_access_unread()
            && state.needs_access_choice(self.conversation_draft)
        {
            Some(state.access_problem().unwrap_or("Choose access before sending"))
        } else {
            self.work_place
                .as_ref()
                .and_then(|place| place.workspace.blocker())
                .or_else(|| self.recheck.and_then(child::RecheckState::blocker))
        }
    }
}

impl AgentController {
    pub(crate) fn folder_picker_open(&self) -> bool {
        self.composer.folder_picker(&self.state).is_some()
    }

    pub(crate) fn draft_copy(&self) -> Option<&crowbar_protocol::lever::ProjectCopy> {
        self.composer.draft_copy(&self.state)
    }

    pub(super) fn panel_covers_thread(&self) -> bool {
        self.project_form_open() || self.confirm_promotion() || self.folder_picker_open()
    }

    pub(crate) fn confirming_retry(&self) -> bool {
        self.unfolded.asking_retry(&self.state).is_some() || self.unfolded.confirming_move(&self.state).is_some()
    }

    pub(crate) fn picking_retry(&self) -> Option<u64> {
        self.unfolded
            .retry
            .as_ref()
            .filter(|retry| retry.stage == RetryStage::Pick)
            .map(|retry| retry.turn)
    }

    pub(crate) fn header_menu_open(&self) -> bool {
        self.unfolded.header_menu
    }

    pub(crate) fn forking(&self) -> bool {
        self.in_hand.forks.pending()
    }

    pub(crate) fn parent_state(&self) -> Option<std::sync::Arc<AgentState>> {
        self.in_hand.child.parent(&self.state)
    }

    /// Builds a narrow read-only snapshot for a single `AgentSurface::render`
    /// frame without cloning saved drafts, submission tracking, or fetch guards.
    pub(crate) fn render_snapshot(&self) -> AgentRenderSnapshot {
        let menu = self.menu();
        let list_snapshot = self.slash_menu.list_snapshot(menu.as_ref());
        let pending_question = self.pending_question();
        let pending_ask = self.current_ask(pending_question.as_ref());
        let parent_state = self.parent_state();
        let recheck = self.state.thread().and_then(|id| self.composer.rechecks.get(id));
        let mut unsent_threads: Vec<_> = self
            .visible_drafts()
            .filter(|draft| !self.project.draft_in_archive(draft))
            .cloned()
            .collect();
        for draft in &mut unsent_threads {
            let in_view = self.composer.draft_folder(draft) == self.state.cwd();
            self.state.draft_labels(
                draft.project.as_ref().map(|p| &p.start),
                in_view,
                draft.inherited_instance,
                &mut draft.instance,
                &mut draft.model,
            );
        }
        AgentRenderSnapshot {
            state: self.state.clone(),
            stopping: self.stopping_threads().clone(),
            folder_picker: self.composer.folder_picker(&self.state).cloned(),
            work_place: self.composer.work_place(&self.state),
            fork_left_out: self.composer.fork_left_out(&self.state),
            own_copy_facts: self.composer.own_copy_facts(&self.state),
            forking: self.forking(),
            launch: self.in_hand.launch.notice(),
            place: self.in_hand.place(&self.state),
            back_from_visit: self.in_hand.before_visit.is_some(),
            decision: if let Some(Visit::Decision { link, .. }) = &self.in_hand.before_visit
                && self.state.connected()
                && self.state.thread() == Some(&link.thread)
            {
                self.state
                    .open_thread_summary()
                    .and_then(|row| row.decisions.iter().find(|d| &d.link == link))
                    .cloned()
            } else {
                None
            },
            goal_check: if let Some(Visit::Goals { place, .. }) = &self.in_hand.before_visit
                && let crowbar_protocol::lever::GoalDestination::Check { id } = &place.link.target
                && self.state.thread() == Some(&place.link.thread)
            {
                Some(id.clone())
            } else {
                None
            },
            back_from_list: self.list_destination().is_some(),
            parent_place: parent_state.as_deref().and_then(|p| self.in_hand.place(p)),
            parent_state,
            task_evidence: self.in_hand.child.evidence.clone(),
            task_details: self.in_hand.child.details,
            repeat_assignment: self.in_hand.child.repeat.clone(),
            asking_retry: self
                .unfolded
                .asking_retry(&self.state)
                .map(|(turn, choice)| (turn, choice.clone())),
            retry_move: self.unfolded.confirming_move(&self.state).cloned(),
            picking_retry: self.picking_retry(),
            recovering_group: self
                .in_hand
                .child
                .recovering
                .as_ref()
                .map(|request| request.group.clone()),
            confirm_promotion: self.confirm_promotion(),
            recheck: recheck.map(|draft| self.in_hand.child.recheck(&self.state, &draft.task)),
            unedited_recheck: recheck.is_some_and(|draft| draft.original == self.composer.current_draft),
            checking_evidence: self.in_hand.child.checking,
            draft: self.composer.current_draft.clone(),
            checking_start: self.checking_start(),
            checking_commands: self.checking_commands(),
            checking_receipt: self.composer.checking_receipt,
            retryable_receipt: self.composer.retryable_receipt(&self.state).map(str::to_owned),
            receipt_elsewhere: self.composer.receipt_for_other_draft(&self.state),
            can_change_destination: self.can_change_destination(),
            draft_recovery: self.draft_recovery(),
            staged_quotes: self.composer.current_quotes(&self.state),
            removed_quotes: self.composer.removed_quotes(&self.state),
            staged_images: self.composer.current_images(&self.state),
            staged_documents: self.composer.current_documents(&self.state),
            staged_secrets: self.staged_secrets(),
            staged_delegate: self.composer.current_delegate(&self.state),
            staged_goal: self.composer.current_goal(&self.state).cloned(),
            intake_progress: self.composer.intake_progress(&self.state),
            attachment_notice: self.composer.notices.visible().cloned(),
            draft_save_failed: self.composer.save_failed,
            draft_threads: self.composer.draft_thread_ids(),
            conversation_draft: self.composer.in_conversation_draft(),
            unsent_threads,
            focused_project: self.in_hand.history.focused.clone(),
            selected_thread: match (self.state.list_view(), &self.in_hand.history.selected) {
                (true, selected) => selected.as_ref().and_then(Selection::thread).map(str::to_owned),
                _ => self.state.thread().map(str::to_owned),
            },
            active_unsent: match (self.state.list_view(), &self.in_hand.history.selected) {
                (true, Some(Selection::Draft(id))) => Some(id.clone()),
                _ => self.composer.active_unsent.clone(),
            },
            menu: menu.map(std::sync::Arc::new),
            list_snapshot,
            highlight: self.slash_menu.highlight,
            confirm_delete: self.in_hand.confirm_delete(),
            deleting_moved_archive: self.in_hand.deleting_moved_archive(),
            delete_target: self
                .in_hand
                .delete_target()
                .filter(|id| self.state.thread() != Some(id.as_str()))
                .cloned(),
            looked_at: self
                .in_hand
                .looked_at(&self.state)
                .filter(|_| !self.panel_covers_thread())
                .map(str::to_string),
            project: self.project.clone(),
            undo: self.in_hand.organization.label(&self.state, &self.project),
            project_form_open: self.project_form_open(),
            expanded_acts: self.unfolded.expanded_acts.clone(),
            whole_acts: self.unfolded.whole_acts.clone(),
            whole_requests: self.unfolded.whole_requests.clone(),
            expanded_bursts: self.unfolded.expanded_bursts.clone(),
            collapsed_bursts: self.unfolded.collapsed_bursts.clone(),
            expanded_thoughts: self.unfolded.expanded_thoughts.clone(),
            open_briefs: self.unfolded.open_briefs.clone(),
            expanded_context: self.unfolded.expanded_context.clone(),
            opened_turns: self.unfolded.opened_turns.clone(),
            changes: self.unfolded.changes.clone(),
            open_subagent: self.unfolded.open_subagent.clone(),
            subagent_draft: self
                .unfolded
                .subagent_drafts
                .get(&self.state, self.unfolded.showing_subagent(&self.state)),
            collapsed_live_footers: self.unfolded.collapsed_live_footers.clone(),
            collapsed_subagent_footers: self.unfolded.collapsed_subagent_footers.clone(),
            side_choices: self.unfolded.side_choices,
            waits_folded: self.unfolded.waits_folded || pending_ask.as_ref().is_some_and(|ask| !ask.collapsed),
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
            pending_ask: pending_ask.map(std::sync::Arc::new),
        }
    }
}
