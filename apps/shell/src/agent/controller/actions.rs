// SPDX-License-Identifier: MIT
use crowbar_actions::{ActionError, git::CloneField};
use crowbar_protocol::lever::{CONTINUE_MESSAGE, DecisionLink, LaunchWorkspace, RequestLink, SendRetry, TaskSummary};

use super::super::types::{AgentCommand, RequestView, SendWorkspace, ThreadSource, request_view};
use super::composer::work_folders::Desk;
use super::*;

impl AgentController {
    pub(super) fn draft_recovery(&self) -> Option<DraftRecovery> {
        if self.can_change_destination() && self.can_open_project_panel() && !self.fetches.checking_start() {
            self.project.draft_recovery(&self.state)
        } else {
            None
        }
    }

    /// Marks a picture or a video of `thread` as opening, unless it is already.
    fn begin_launch(&mut self, thread: &str, id: &str) -> Option<std::time::Instant> {
        if self.state.list_view() || !self.state.connected() {
            return None;
        }
        let started = std::time::Instant::now();
        let accepted = if self.state.thread() == Some(thread) {
            self.state.begin_launch(id, started)
        } else {
            self.in_hand.child.begin_launch(&self.state, thread, id, started)
        };
        accepted.then_some(started)
    }

    pub(super) fn refuse(&mut self, why: String, effects: &mut Vec<AgentEffect>) {
        self.composer.said_of = Some(self.composer.current_draft.clone());
        self.state.show_error(why);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn conversation_workspace(&mut self, effects: &mut Vec<AgentEffect>) -> Option<Box<SendWorkspace>> {
        let folder = self.state.cwd().filter(|cwd| !cwd.is_empty());
        let row = self.state.open_thread_summary();
        let Some(folder) = folder.filter(|cwd| row.is_none_or(|row| row.cwd == *cwd)) else {
            self.refuse(
                "Open the project again to check the working folder before sending.".into(),
                effects,
            );
            return None;
        };
        let workspace = match row.and_then(|row| row.copy.as_deref()) {
            Some(copy) => LaunchWorkspace::ExistingCopy {
                id: Some(copy.copy_id.clone()),
                path: Some(folder.to_owned()),
            },
            None => LaunchWorkspace::Root {
                folder: Some(folder.to_owned()),
            },
        };
        Some(Box::new(SendWorkspace {
            folder: folder.to_owned(),
            workspace,
        }))
    }

    pub(super) fn move_draft(&mut self, change: impl FnOnce(&mut AgentState), effects: &mut Vec<AgentEffect>) {
        let recheck = self.state.folder_choices_shown();
        change(&mut self.state);
        if recheck || self.state.new_thread_model().is_some() || self.state.new_thread_effort().is_some() {
            self.fetches.recheck_destination(&mut self.state, effects);
        }
    }

    pub(super) fn folder_action(&mut self, action: FolderAction, effects: &mut Vec<AgentEffect>) -> bool {
        let return_to = self
            .composer
            .folder_picker(&self.state)
            .filter(|_| matches!(action, FolderAction::Close))
            .and_then(|picker| picker.goal.as_ref())
            .map(|scope| scope.work.goal.clone());
        let mut desk = Desk {
            movable: self.can_change_destination(),
            state: &mut self.state,
            project: &self.project,
        };
        let taken = self.composer.folder_act(action, &mut desk, effects);
        if taken
            && let Some(id) = return_to
            && self.composer.folder_picker(&self.state).is_none()
        {
            self.project.goal_action(
                GoalAction::View(id),
                &self.state,
                || self.composer.operation_key(),
                effects,
            );
        }
        taken
    }

    /// Applies a `ThreadAction`. Returns `true` when it ran reconciliation and
    /// drawer notification, or `false` if it returned early without doing so.
    pub(super) fn apply_action(&mut self, action: ThreadAction, effects: &mut Vec<AgentEffect>) -> bool {
        let was_header_menu = std::mem::take(&mut self.unfolded.header_menu);
        let allowed_while_busy = matches!(
            action,
            ThreadAction::Act(_)
                | ThreadAction::ActWhole(_)
                | ThreadAction::RequestWhole(_)
                | ThreadAction::WorkBurst(_)
                | ThreadAction::Thought(_)
                | ThreadAction::Brief(_)
                | ThreadAction::BriefWhole(_)
                | ThreadAction::ReadThought { .. }
                | ThreadAction::ReadAct { .. }
                | ThreadAction::OpenGeneratedImage(_)
                | ThreadAction::OpenVideo(_)
                | ThreadAction::Context(_)
                | ThreadAction::UndoFiles(_)
                | ThreadAction::ChangeView
                | ThreadAction::Changes { .. }
                | ThreadAction::Subagent(_)
                | ThreadAction::CloseSubagent
                | ThreadAction::StopSubagent(_)
                | ThreadAction::MessageSubagent(_)
                | ThreadAction::Waits
                | ThreadAction::ToggleLiveFooter(_)
                | ThreadAction::ToggleSubagentFooter(_)
                | ThreadAction::StopWaitingChild(_)
                | ThreadAction::StopWaitingTurn
                | ThreadAction::StopRunning(_)
                | ThreadAction::HeaderMenu
                | ThreadAction::SignIn(_)
                | ThreadAction::CancelRetry
                | ThreadAction::OpenSettings { .. }
                | ThreadAction::Unqueue(_)
                | ThreadAction::EndWait(_)
                | ThreadAction::CancelMakeProject
                | ThreadAction::CancelClone
                | ThreadAction::EditClone
                | ThreadAction::CancelRepeat
                | ThreadAction::CancelPromotion
                | ThreadAction::ToggleShareMenu
                | ThreadAction::PickClipboardShare(_)
                | ThreadAction::ClearClipboardShare
                | ThreadAction::ClearDesktopSoundShare
                | ThreadAction::ToggleVisualShareMenu
                | ThreadAction::SelectVisualTarget(_)
                | ThreadAction::PickVisualShare { .. }
                | ThreadAction::ClearVisualShare
                | ThreadAction::RevokeVisualAllowance(_)
                | ThreadAction::ToggleUseShareMenu
                | ThreadAction::PickUseShare { .. }
                | ThreadAction::ClearUseShare
                | ThreadAction::RevokeUseShare(_)
                | ThreadAction::Rename { .. }
                | ThreadAction::MoveProject { .. }
                | ThreadAction::RecentProjects
                | ThreadAction::RemoveProject(_)
                | ThreadAction::UpdateProject(_)
                | ThreadAction::DismissUndo
                | ThreadAction::AnswerClosing { .. }
                | ThreadAction::RegenerateTitle(_)
                | ThreadAction::MarkUnread(_)
                | ThreadAction::Guidance { .. }
                | ThreadAction::Copy { .. }
                | ThreadAction::CopyMessage { .. }
                | ThreadAction::DiscardDraft(_)
        ) || (self.project.choosing_parent
            && matches!(action, ThreadAction::ToggleProjectBrowse))
            || (self.state.may_leave()
                && matches!(
                    action,
                    ThreadAction::List
                        | ThreadAction::New
                        | ThreadAction::ProjectConversation(_)
                        | ThreadAction::OpenConversation { .. }
                        | ThreadAction::NewInProject(_)
                        | ThreadAction::Open(_)
                        | ThreadAction::OpenDraft(_)
                        | ThreadAction::OpenRequest(_)
                        | ThreadAction::OpenDecision(_)
                        | ThreadAction::VisitActivity(_)
                        | ThreadAction::BackFromSide
                        | ThreadAction::FocusProject(_)
                        | ThreadAction::LauncherPrompt { .. }
                ));
        if self.state.is_busy() && !allowed_while_busy {
            return false;
        }
        match action {
            ThreadAction::BackFromSide => {
                let Some(parent) = self.state.side_parent().map(str::to_owned) else {
                    return false;
                };
                return self.apply_action(ThreadAction::Open(parent), effects);
            }
            ThreadAction::SideChoices(page) => {
                self.unfolded.side_choices = page;
            }
            ThreadAction::Side { thread, quote } => {
                if self.state.thread() != Some(&thread) {
                    return false;
                }
                return self.open_side(None, quote.map(|q| *q), effects);
            }
            ThreadAction::AddToConversation { thread, quote } => {
                if self.state.thread() != Some(&thread) || !self.state.connected() || self.state.list_view() {
                    return false;
                }
                let Some(parent) = self.state.side_parent().map(str::to_owned).filter(|id| {
                    self.state
                        .threads()
                        .iter()
                        .any(|row| !row.archived && row.thread == *id)
                }) else {
                    return false;
                };
                self.open_thread(parent, effects);
                self.stage_side_quote(*quote, effects);
            }
            ThreadAction::FocusProject(Some(id)) => {
                if self.project.saving || self.project.get(&id).is_none() {
                    return false;
                }
                let last = self
                    .in_hand
                    .history
                    .last
                    .get(&id)
                    .filter(|selection| match selection {
                        Selection::Conversation { thread, project } => {
                            project == &id && self.matches_conversation(project, thread)
                        }
                        Selection::Thread(key) => self
                            .state
                            .threads()
                            .iter()
                            .any(|t| !t.archived && t.thread == *key && t.project.as_ref() == Some(&id)),
                        Selection::Draft(key) => self
                            .composer
                            .unsent_threads
                            .iter()
                            .any(|draft| draft.id == *key && draft.project.as_ref().is_some_and(|p| p.id == id)),
                    })
                    .cloned();
                if !self.apply_action(ThreadAction::List, effects) {
                    return false;
                }
                self.in_hand.before_list = Some(Origin::target(
                    last.as_ref().map_or(ThreadAction::List, Selection::open),
                ));
                let history = &mut self.in_hand.history;
                history.selected = last;
                history.visit(&id);
                history.focused = Some(id);
                return true;
            }
            ThreadAction::FocusProject(None) => {
                if self.project.saving {
                    return false;
                }
                self.in_hand.history.focused = None;
                return self.apply_action(ThreadAction::List, effects);
            }
            ThreadAction::MoveProject { .. } | ThreadAction::RecentProjects => {
                let history = &mut self.in_hand.history;
                let order = history.current_order(&self.project.saved);
                if let ThreadAction::MoveProject { project, up } = action {
                    history.move_project(&project, up, &mut self.project.saved);
                } else {
                    history.by_recent_use(&mut self.project.saved);
                }
                if order.changed(history, &self.project.saved) {
                    self.in_hand.organization.remember(Undo::Order(Box::new(order)));
                }
            }
            ThreadAction::RemoveProject(id) => {
                let Some(project) = self.project.get(&id) else {
                    return false;
                };
                if !self.state.connected() || self.project.saving {
                    return false;
                }
                self.in_hand
                    .organization
                    .pending(Undo::RemoveProject(Box::new(project.clone())));
                self.state.clear_error();
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::RemoveProject(id)));
            }
            ThreadAction::UpdateProject(change) => {
                let Some(project) = self.project.get(&change.project) else {
                    return false;
                };
                if !self.state.connected() {
                    return false;
                }
                if let Some(undo) = Undo::label_change(project, &change) {
                    self.in_hand.organization.pending(undo);
                }
                self.state.clear_error();
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::UpdateProject(*change)));
            }
            ThreadAction::Goal(GoalAction::Copies(target, choice)) => {
                let Some((project, thread)) = goal_conversation(&self.state, &self.project) else {
                    return false;
                };
                let Some(panel) = self.project.goals().filter(|panel| {
                    panel.project == project
                        && panel.thread == thread
                        && panel.can_change()
                        && panel.edit.is_none()
                        && panel.history.is_none()
                }) else {
                    return false;
                };
                let Some(row) = panel.current().filter(|row| target.matches(row)) else {
                    return false;
                };
                if !self.state.connected() || self.composer.folder_picker(&self.state).is_some() {
                    return false;
                }
                let status = panel.status.get(&target.id);
                if let GoalCopies::Result(point) = &choice {
                    if status
                        .and_then(|status| status.integration.as_ref())
                        .is_none_or(|saved| saved.point != *point)
                    {
                        return false;
                    }
                } else if row.state != crowbar_protocol::lever::GoalState::Open
                    || matches!(&choice, GoalCopies::Versions { .. })
                        && status.is_none_or(|s| {
                            !s.version_groups
                                .iter()
                                .any(|group| GoalCopies::versions(group) == choice)
                        })
                {
                    return false;
                }
                let scope = StagedGoal {
                    project: project.to_owned(),
                    work: crowbar_protocol::lever::GoalWork {
                        goal: target.id,
                        expected_revision: target.revision,
                    },
                    title: row.text.clone(),
                };
                self.composer.goal_copies(thread.to_owned(), scope, choice, effects);
                self.project.close();
                self.state.clear_error();
            }
            ThreadAction::Goal(GoalAction::Message(target)) => {
                let Some((project, thread)) = goal_conversation(&self.state, &self.project) else {
                    return false;
                };
                let Some(row) = self
                    .project
                    .goals()
                    .filter(|panel| {
                        panel.project == project && panel.thread == thread && panel.can_change() && panel.edit.is_none()
                    })
                    .and_then(GoalsPanel::current)
                    .filter(|row| target.matches(row) && row.state == crowbar_protocol::lever::GoalState::Open)
                else {
                    return false;
                };
                if !self.state.connected() || self.composer.rechecks.contains_key(thread) {
                    return false;
                }
                self.composer.goals.insert(
                    thread.to_owned(),
                    StagedGoal {
                        project: project.to_owned(),
                        work: crowbar_protocol::lever::GoalWork {
                            goal: target.id,
                            expected_revision: target.revision,
                        },
                        title: row
                            .text
                            .split_whitespace()
                            .collect::<Vec<_>>()
                            .join(" ")
                            .chars()
                            .take(120)
                            .collect(),
                    },
                );
                self.project.close();
                self.state.clear_error();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::Goal(action) => {
                if action.opens() {
                    if !self.can_open_project_panel() {
                        return false;
                    }
                    self.shares.close_share_menu();
                    self.fetches.picker_put_away();
                    self.state.clear_error();
                }
                let taken = self
                    .project
                    .goal_action(action, &self.state, || self.composer.operation_key(), effects);
                if taken {
                    effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
                }
                return taken;
            }
            ThreadAction::Note(action) => {
                if action.opens() {
                    if !self.can_open_project_panel() {
                        return false;
                    }
                    self.shares.close_share_menu();
                    self.fetches.picker_put_away();
                }
                if action.opens() || matches!(action, NoteAction::Search(_) | NoteAction::Filter(_)) {
                    self.state.clear_error();
                }
                return self.project.note_action(action, &self.state, effects);
            }
            ThreadAction::UndoOrganization => self.undo_organization(effects),
            ThreadAction::DismissUndo => self.in_hand.organization.dismiss(),
            ThreadAction::FinishThread { thread, finished } => {
                let Some(row) = self.state.threads().iter().find(|row| row.thread == thread) else {
                    return false;
                };
                if !self.state.connected()
                    || row.archived
                    || row.finished == finished
                    || row.working
                    || row.waiting
                    || row.queued
                {
                    return false;
                }
                let turns = row.turns;
                self.in_hand.organization.pending(Undo::Finish {
                    thread: thread.clone(),
                    turns,
                    finished,
                });
                self.state.clear_error();
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::FinishThread {
                    thread,
                    turns,
                    finished,
                }));
            }
            ThreadAction::RestoreThread(thread) => {
                if !self.state.connected()
                    || self.project.saving
                    || !self.state.threads().iter().any(|row| {
                        row.thread == thread && row.archived && !row.moved_away && !self.project.thread_in_archive(row)
                    })
                {
                    return false;
                }
                self.state.clear_error();
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::RestoreThread(thread)));
            }
            ThreadAction::ConfirmProjectArchive { project, revision } => {
                if !self.can_open_project_panel()
                    || !matches!(&self.project.panel,
                    ProjectPanel::ReviewArchive { preview: Some(preview), .. }
                        if preview.project == project && preview.revision == revision)
                {
                    return false;
                }
                let request = self.project.saving_archive(&project);
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::ArchiveProject {
                    project,
                    revision,
                    request,
                }));
            }
            ThreadAction::RestoreProject { project, archive } => {
                if self.project.saving
                    || !self.state.connected()
                    || self.project.archived(&project).and_then(|p| p.archive.as_ref()) != Some(&archive)
                {
                    return false;
                }
                self.state.clear_error();
                let request = self.project.saving_archive(&project);
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::RestoreProject {
                    project,
                    archive,
                    request,
                }));
            }
            ThreadAction::Fork { thread, point } => {
                if self.in_hand.forks.pending() || !self.state.connected() {
                    return false;
                }
                let Some(key) = self.composer.operation_key() else {
                    self.state
                        .show_error("Could not prepare a fork request. Reopen the drawer and try again.");
                    effects.push(AgentEffect::NotifyDrawer);
                    return false;
                };
                let request = crowbar_protocol::lever::ForkThread {
                    thread,
                    key,
                    point: Some(point),
                    before: false,
                };
                self.in_hand.forks.begin(request, None, &self.state, effects);
            }
            ThreadAction::CopyMessage { thread, point } => {
                if self.state.thread() != Some(thread.as_str()) {
                    return false;
                }
                let Some(turn) = self.state.turns().iter().find(|t| t.turn == point.turn) else {
                    return false;
                };
                match point.message {
                    crowbar_protocol::lever::ForkMessage::Message => {
                        if let Some(offset) = turn.next_message_offset() {
                            if !self.state.connected() {
                                return false;
                            }
                            self.in_hand.forks.read_message(
                                thread,
                                point,
                                offset,
                                super::forks::PendingMessageAction::Copy,
                                effects,
                            );
                            return true;
                        }
                        if turn.message.trim().is_empty() {
                            return false;
                        }
                        effects.push(AgentEffect::Copy(turn.message.clone()));
                    }
                    crowbar_protocol::lever::ForkMessage::Steer(index) => {
                        let Some(steer) = turn.steered.get(index as usize) else {
                            return false;
                        };
                        if steer.text.trim().is_empty() {
                            return false;
                        }
                        effects.push(AgentEffect::Copy(steer.text.clone()));
                    }
                    crowbar_protocol::lever::ForkMessage::Reply => return false,
                }
            }
            ThreadAction::EditMessage { thread, point } => {
                if self.in_hand.forks.pending()
                    || self.state.is_busy()
                    || !self.state.connected()
                    || self.state.thread() != Some(thread.as_str())
                {
                    return false;
                }
                let Some(current) = self
                    .state
                    .threads()
                    .iter()
                    .find(|row| {
                        !row.archived
                            && row.thread == thread
                            && row.parent.is_none()
                            && row.side.as_ref().is_none_or(|s| s.independent)
                            && row.project_choices.is_empty()
                    })
                    .cloned()
                else {
                    return false;
                };
                let Some(turn) = self.state.turns().iter().find(|t| t.turn == point.turn) else {
                    return false;
                };
                let text = match point.message {
                    crowbar_protocol::lever::ForkMessage::Message => {
                        if let Some(offset) = turn.next_message_offset() {
                            self.in_hand.forks.read_message(
                                thread,
                                point,
                                offset,
                                super::forks::PendingMessageAction::Edit,
                                effects,
                            );
                            return true;
                        }
                        turn.message.clone()
                    }
                    crowbar_protocol::lever::ForkMessage::Steer(index) => {
                        let Some(steer) = turn.steered.get(index as usize) else {
                            return false;
                        };
                        steer.text.clone()
                    }
                    crowbar_protocol::lever::ForkMessage::Reply => return false,
                };
                if text.trim().is_empty() {
                    return false;
                }
                if point.turn == 1 && point.message == crowbar_protocol::lever::ForkMessage::Message {
                    let project = current
                        .project
                        .as_ref()
                        .filter(|id| self.project.get(id).is_some())
                        .cloned();
                    let next = project.map_or(ThreadAction::New, ThreadAction::NewInProject);
                    if !self.apply_action(next, effects) {
                        return false;
                    }
                    self.set_composer_text(text, effects);
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                    return true;
                }
                let Some(key) = self.composer.operation_key() else {
                    self.state
                        .show_error("Could not prepare an edit fork request. Reopen the drawer and try again.");
                    effects.push(AgentEffect::NotifyDrawer);
                    return false;
                };
                let request = crowbar_protocol::lever::ForkThread {
                    thread,
                    key,
                    point: Some(point),
                    before: true,
                };
                self.in_hand.forks.begin(request, Some(text), &self.state, effects);
            }
            ThreadAction::WorkFolder(FolderAction::OpenVersion { review, task }) => {
                let Some(picker) = self
                    .composer
                    .folder_picker(&self.state)
                    .filter(|picker| !picker.busy() && self.state.connected() && !self.state.in_side())
                else {
                    return false;
                };
                let Some(versions) = picker
                    .versions
                    .as_ref()
                    .and_then(|versions| versions.review.as_ref())
                    .filter(|r| r.review == review)
                else {
                    return false;
                };
                let Some(row) = versions
                    .versions
                    .iter()
                    .find(|row| row.task == task && row.latest.is_some())
                else {
                    return false;
                };
                let Some(child) = &row.child else { return false };
                if let (Some(scope), Some(goal)) = (&picker.goal, &versions.goal) {
                    if self.state.thread() != Some(&goal.thread)
                        || scope.work != goal.work()
                        || !self.state.threads().iter().any(|current| {
                            current.thread == child.thread
                                && !current.archived
                                && current.closing.is_none()
                                && current.project.as_ref() == Some(&scope.project)
                                && current.copy.as_deref() == Some(&row.copy)
                                && current
                                    .parent
                                    .as_ref()
                                    .is_some_and(|parent| !parent.independent && parent.thread == versions.thread)
                        })
                    {
                        self.composer.version_unavailable(&self.state);
                        effects.push(AgentEffect::NotifyDrawer);
                        return false;
                    }
                    let destination = ThreadAction::OpenConversation {
                        project: scope.project.clone(),
                        thread: goal.thread.clone(),
                    };
                    let place = GoalPlace {
                        target: GoalTarget {
                            id: goal.goal.clone(),
                            revision: goal.current_revision,
                        },
                        history: false,
                        link: crowbar_protocol::lever::GoalLink {
                            thread: child.thread.clone(),
                            turn: child.turn,
                            target: crowbar_protocol::lever::GoalDestination::Task { id: task },
                        },
                        version_group: Some(versions.group.clone()),
                        offset: 0,
                        selection: None,
                    };
                    let thread = child.thread.clone();
                    self.composer.leave_versions(goal.thread.clone());
                    let visit = self.goal_visit(destination, Box::new(place), false);
                    self.open_thread(thread, effects);
                    self.in_hand.before_visit = Some(visit);
                } else if self.state.thread() == Some(&versions.thread)
                    && self.state.tasks().any(|current| {
                        current.id == task
                            && !current.independent
                            && current.child == row.child
                            && current.copy.as_ref().and_then(|copy| copy.made.as_ref()) == Some(&row.copy)
                    })
                {
                    return self.apply_action(ThreadAction::Open(child.thread.clone()), effects);
                } else {
                    return false;
                }
            }
            ThreadAction::WorkFolder(action) => return self.folder_action(action, effects),
            ThreadAction::List => {
                let previous = self.current_origin();
                self.unfolded.changes = None;
                self.unfolded.open_subagent = None;
                self.composer.put_away_blank(&self.state);
                self.asks.put_away(&mut self.composer.drafts);
                self.asks.sync_composer_placeholder(&self.state, false, effects);
                self.composer.active_unsent = None;
                self.composer.sticky_quote_target = None;
                self.composer.notices = Default::default();
                if self.state.thread().is_none()
                    && !self.composer.unsent_threads.is_empty()
                    && !self.state.destination_chosen()
                {
                    self.state.choose_destination(None);
                }
                self.state.enter_list_view();
                self.in_hand.leave_thread();
                self.in_hand.before_list = Some(previous);
                self.shares.close_share_menu();
                self.project.close();
                effects.push(AgentEffect::ResetScroll);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::FindDestination { new_thread } => {
                if self.project.saving || !new_thread && !self.can_change_destination() {
                    return false;
                }
                self.shares.close_share_menu();
                self.fetches.picker_put_away();
                self.project.open(ProjectPanel::Destination { new_thread }, effects);
            }
            ThreadAction::SetDestination(id) if matches!(self.project.panel, ProjectPanel::Move { .. }) => {
                self.project.review_move(&self.state, id.as_deref(), effects);
            }
            ThreadAction::LaunchIn(project) => self.launch_in(project, effects),
            ThreadAction::RetryLaunch(key) => {
                if self.state.connected() {
                    self.in_hand.launch.retry(&key, effects);
                }
            }
            ThreadAction::SetMoveExcerpt(text) => self.project.move_excerpt(text),
            ThreadAction::MoveConversation => self.project.confirm_move(&self.state, false, effects),
            ThreadAction::UndoMove => self.project.confirm_move(&self.state, true, effects),
            ThreadAction::StartFresh => {
                if let Some(quote) = self.project.fresh_quote(&self.state) {
                    match self.composer.add_quote_to_target(&self.state, quote) {
                        Ok(draft) => return self.apply_action(ThreadAction::OpenDraft(draft), effects),
                        Err(message) => self.refuse(message.into(), effects),
                    }
                }
            }
            ThreadAction::RecoverFolder(path) => {
                if self.can_open_project_panel() {
                    self.project.recover_folder(&path, effects);
                }
            }
            ThreadAction::RecoverDraft(recovery) => {
                if self.draft_recovery().as_ref() != Some(&recovery) {
                    return false;
                }
                let panel = match recovery {
                    DraftRecovery::ChooseDestination(_) => ProjectPanel::Destination { new_thread: false },
                    DraftRecovery::Folder(request) => ProjectPanel::Recover {
                        request,
                        locate: false,
                        from_draft: true,
                    },
                };
                self.shares.close_share_menu();
                self.fetches.picker_put_away();
                self.project.open(panel, effects);
            }
            ThreadAction::BrowseRecovery { locate } => {
                if self.can_open_project_panel() {
                    self.project.browse_recovery(locate, effects);
                }
            }
            ThreadAction::ConfirmRecovery => self.project.confirm_recovery(&self.state, effects),
            ThreadAction::SetDestination(id) => {
                let ProjectPanel::Destination { new_thread } = self.project.panel else {
                    return false;
                };
                if new_thread {
                    return self.apply_action(id.map_or(ThreadAction::New, ThreadAction::NewInProject), effects);
                }
                if !self.can_change_destination() {
                    return false;
                }
                let project = match id {
                    Some(id) => {
                        let Some(project) = self.project.get(&id) else {
                            return false;
                        };
                        Some(project.clone())
                    }
                    None => None,
                };
                self.project.close();
                if self.state.draft_project().map(|draft| &draft.id) != project.as_ref().map(|chosen| &chosen.id) {
                    self.composer.leave_workspace();
                }
                self.move_draft(|state| state.choose_destination(project), effects);
                self.composer.refresh_active_unsent_meta(&self.state);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::OpenConversation { project, thread } => {
                if self.project.saving || !self.state.connected() {
                    return false;
                }
                if !self.matches_conversation(&project, &thread) {
                    self.state
                        .show_error("The project conversation changed. Open the project again.");
                    effects.push(AgentEffect::NotifyDrawer);
                    return false;
                }
                self.open_source(ThreadSource::Project { thread, project }, effects);
            }
            ThreadAction::ProjectConversation(id) => {
                if self.project.saving {
                    return false;
                }
                let Some(project) = self.project.get(&id) else {
                    return false;
                };
                self.in_hand.history.visit(&id);
                if let Some(row) = project.conversation(self.state.threads()) {
                    if row.archived {
                        return self.apply_action(ThreadAction::ArchivedThread(row.thread.clone()), effects);
                    }
                    if !self.state.connected() {
                        return false;
                    }
                    self.open_source(
                        ThreadSource::Project {
                            thread: row.thread.clone(),
                            project: id,
                        },
                        effects,
                    );
                } else {
                    let draft = self.composer.conversation_draft(project);
                    self.open_draft(draft, effects);
                }
            }
            ThreadAction::New | ThreadAction::NewInProject(_) => {
                if self.project.saving {
                    return false;
                }
                let project = if let ThreadAction::NewInProject(id) = action {
                    let Some(project) = self.project.get(&id) else {
                        return false;
                    };
                    let project = project.clone();
                    self.in_hand.history.visit(&id);
                    Some(project)
                } else {
                    None
                };
                let same = project::same_destination(self.state.draft_project(), project.as_ref());
                if self.state.thread().is_none()
                    && !self.state.list_view()
                    && !self.composer.has_current_content(&self.state)
                    && !self.state.in_side()
                    && same
                    && !self.state.needs_first_run_card()
                {
                    self.project.close();
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                    effects.push(AgentEffect::NotifyDrawer);
                    return true;
                }
                self.new_draft(project, None, effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::LauncherPrompt { text, send } => {
                if text.trim().is_empty() || self.refuses_prompt(send).is_some() {
                    return false;
                }
                self.new_draft(None, Some(text), effects);
                if self.state.needs_first_run_card() {
                    effects.push(AgentEffect::Focus(FocusTarget::Surface));
                } else {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::Open(thread) => {
                if !self.state.connected() {
                    return false;
                }
                self.open_thread(thread, effects);
            }
            ThreadAction::VisitActivity(thread) => {
                if !self.state.connected() || !self.can_open_desktop_target() {
                    return false;
                }
                let previous = self.visit_origin();
                self.open_thread(thread, effects);
                self.in_hand.before_visit = Some(Visit::Activity(previous));
            }
            ThreadAction::OpenRequest(link) => {
                self.begin_decision(link.into(), effects);
                return false;
            }
            ThreadAction::OpenDecision(link) => {
                if link.target.group().is_some() {
                    self.begin_decision(link, effects);
                }
                return false;
            }
            ThreadAction::BackFromList => {
                let Some(previous) = self.list_destination() else {
                    return false;
                };
                if let ThreadAction::Open(thread) = &previous
                    && self.in_hand.has_opened(thread)
                    && self.state.return_from_list(thread)
                {
                    self.in_hand.before_list = None;
                    self.in_hand.restore_history(&self.state, effects);
                    self.restore_thread_view(effects);
                    effects.push(AgentEffect::Focus(self.in_hand.focus(&self.state)));
                } else {
                    let saved = self
                        .in_hand
                        .before_list
                        .as_ref()
                        .and_then(|origin| origin.input.clone());
                    return self.restore_destination(previous, saved, effects);
                }
            }
            ThreadAction::BackFromVisit => {
                let nested = self.history_return();
                let read = match &mut self.in_hand.before_visit {
                    Some(Visit::Goals {
                        origin:
                            Origin {
                                destination: ThreadAction::OpenConversation { thread, project },
                                ..
                            },
                        returning,
                        ..
                    }) => Some((
                        returning,
                        crowbar_protocol::lever::HistoryLink {
                            thread: thread.clone(),
                            project: Some(project.clone()),
                            position: None,
                            point: None,
                        },
                    )),
                    Some(Visit::Search {
                        previous: Some(_),
                        returning,
                        ..
                    }) => nested.map(|link| (returning, link)),
                    _ => None,
                };
                if let Some((returning, link)) = read {
                    if !self.state.connected() || self.project.is_open() || self.project.saving {
                        return false;
                    }
                    let request = crate::agent::types::next_history_request();
                    *returning = Some(request);
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::OpenHistory {
                        request,
                        link,
                    }));
                    return false;
                }
                let Some(Origin {
                    destination: previous,
                    place,
                    input,
                }) = self.in_hand.before_visit.as_ref().map(Visit::origin).cloned()
                else {
                    return false;
                };
                if matches!(previous, ThreadAction::List) {
                    let before_list = self.in_hand.before_list.take();
                    let listed = self.apply_action(ThreadAction::List, effects);
                    self.in_hand.before_list = before_list;
                    return listed;
                }
                if self.project.saving && input.is_some() {
                    return false;
                }
                let destination = if self.visiting_history()
                    && input
                        .as_deref()
                        .is_some_and(|saved| !self.project.draft_in_archive(saved))
                    && matches!(previous, ThreadAction::NewInProject(_))
                {
                    Some(previous.clone())
                } else {
                    self.previous_destination(&previous)
                };
                let Some(destination) = destination else {
                    let listed = self.apply_action(ThreadAction::List, effects);
                    self.in_hand.before_list = input.map(|saved| Origin {
                        destination: previous,
                        place,
                        input: Some(saved),
                    });
                    return listed;
                };
                if let (ThreadAction::Open(thread) | ThreadAction::OpenConversation { thread, .. }, Some(place)) =
                    (&destination, place)
                {
                    self.in_hand.remember(thread.clone(), place);
                }
                return self.restore_destination(destination, input, effects);
            }
            ThreadAction::OpenDraft(draft_id) => {
                if self.project.saving {
                    return false;
                }
                let Some(saved) = self.composer.unsent_threads.iter().find(|d| d.id == draft_id).cloned() else {
                    return false;
                };
                if self.project.draft_in_archive(&saved) {
                    return false;
                }
                self.open_draft(saved, effects);
            }
            ThreadAction::DiscardDraft(draft_id) => {
                let was_active = self.composer.active_unsent.as_deref() == Some(draft_id.as_str());
                let saved = self.composer.discard_for_undo(&draft_id);
                if saved.is_some() || self.composer.discard_unsent(&draft_id) {
                    if let Some(draft) = saved {
                        self.in_hand.organization.remember(Undo::Discard(Box::new(draft)));
                    }
                    if was_active && self.state.thread().is_none() {
                        self.shares.clear_new_thread_shares();
                        self.composer.set_composer_text_only("", effects);
                    }
                    let discarded = Selection::Draft(draft_id.clone());
                    self.in_hand.history.last.retain(|_, row| *row != discarded);
                    if self.in_hand.history.selected.as_ref() == Some(&discarded) {
                        self.in_hand.history.selected = None;
                    }
                    if self
                        .in_hand
                        .before_list
                        .as_ref()
                        .is_some_and(|origin| origin.destination == ThreadAction::OpenDraft(draft_id))
                    {
                        self.in_hand.before_list = Some(Origin::target(ThreadAction::List));
                    }
                }
            }
            ThreadAction::AddProject
            | ThreadAction::HiddenProjects
            | ThreadAction::PairedThreads
            | ThreadAction::Archived
            | ThreadAction::ArchivedProject(_)
            | ThreadAction::ArchivedThread(_)
            | ThreadAction::PreviewProjectArchive(_)
            | ThreadAction::CloneProject
            | ThreadAction::InspectProject(_)
            | ThreadAction::ReviewAction { .. }
            | ThreadAction::ViewRun(_)
            | ThreadAction::AskMove(_)
            | ThreadAction::AskChooseProject
            | ThreadAction::AskMakeProject => {
                if !self.can_open_project_panel() {
                    return false;
                }
                let panel = match action {
                    ThreadAction::AddProject => ProjectPanel::Add,
                    ThreadAction::HiddenProjects if self.project.hidden.iter().any(|p| p.archive.is_none()) => {
                        ProjectPanel::Hidden
                    }
                    ThreadAction::PairedThreads => self.project.start_paired(effects),
                    ThreadAction::Archived => ProjectPanel::Archived,
                    ThreadAction::ArchivedProject(id) if self.project.archived(&id).is_some() => {
                        ProjectPanel::ArchivedProject(id)
                    }
                    ThreadAction::ArchivedThread(thread) => {
                        let Some(row) = self
                            .state
                            .threads()
                            .iter()
                            .find(|row| row.archived && row.thread == thread)
                        else {
                            return false;
                        };
                        let project = row.project.clone().filter(|id| self.project.archived(id).is_some());
                        let transcript = if row.turns == 0 {
                            Some("No messages are saved in Lever. Restore the thread to open its session.".into())
                        } else {
                            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Transcript {
                                thread: thread.clone(),
                            }));
                            None
                        };
                        ProjectPanel::ArchivedThread {
                            thread,
                            project,
                            transcript,
                        }
                    }
                    ThreadAction::PreviewProjectArchive(project) if self.project.get(&project).is_some() => {
                        let request = self.project.next_archive_request();
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::PreviewProjectArchive {
                            project: project.clone(),
                            request: request.clone(),
                        }));
                        ProjectPanel::ReviewArchive {
                            project,
                            request,
                            preview: None,
                        }
                    }
                    ThreadAction::CloneProject if self.project.panel == ProjectPanel::Add => {
                        ProjectPanel::Clone(CloneStep::Edit(String::new()))
                    }
                    ThreadAction::InspectProject(id) if self.project.recoverable(&id).is_some() => {
                        self.in_hand.history.visit(&id);
                        ProjectPanel::Inspect(id)
                    }
                    ThreadAction::ReviewAction { action, copy } if self.project.get(&action.project).is_some() => {
                        ProjectPanel::Action { action, copy }
                    }
                    ThreadAction::ViewRun(key) => ProjectPanel::Run(key),
                    ThreadAction::AskMove(excerpt) => {
                        let Some(thread) = self.state.movable_thread() else {
                            return false;
                        };
                        ProjectPanel::Move {
                            thread: thread.thread.clone(),
                            excerpt: excerpt.filter(|s| !s.trim().is_empty()),
                        }
                    }
                    ThreadAction::AskChooseProject => {
                        let Some(thread) = self
                            .state
                            .open_thread_summary()
                            .filter(|t| !t.archived && t.project.is_none() && !t.project_choices.is_empty())
                        else {
                            return false;
                        };
                        ProjectPanel::Choose {
                            thread: thread.thread.clone(),
                            choices: thread.project_choices.clone(),
                        }
                    }
                    ThreadAction::AskMakeProject if self.state.can_make_project() && !self.state.list_view() => {
                        let Some(thread) = self.state.thread() else {
                            return false;
                        };
                        ProjectPanel::Make(thread.into())
                    }
                    _ => return false,
                };
                self.shares.close_share_menu();
                self.fetches.picker_put_away();
                self.state.clear_error();
                self.project.open(panel, effects);
            }
            ThreadAction::OpenProjectFolder {
                project,
                index,
                path,
                app,
            } => {
                if self.state.connected() {
                    self.project.open_folder(project, index, path, app, effects);
                }
            }
            ThreadAction::ChooseProject(project) => self.project.choose(project, &self.state, effects),
            ThreadAction::ReviewClone => self.project.review_clone(effects),
            ThreadAction::ConfirmClone => self.project.confirm_clone(&self.state, effects),
            ThreadAction::EditClone => self.project.edit_clone(effects),
            ThreadAction::CancelClone => self.project.cancel_clone(),
            ThreadAction::OpenClone => self.project.open_clone(&self.state, effects),
            ThreadAction::CancelMakeProject => {
                self.project.close();
                self.state.clear_error();
                effects.push(AgentEffect::Focus(
                    if self.state.list_view() || self.state.needs_first_run_card() {
                        FocusTarget::Surface
                    } else {
                        FocusTarget::Composer
                    },
                ));
            }
            ThreadAction::PickProjectPlace(place) => {
                self.project.pick_place(&mut self.state, place, effects);
                effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
            }
            ThreadAction::BrowseProjectParent => {
                if self.state.configured() && self.state.connected() {
                    self.project.choose_parent(&mut self.state, effects);
                } else {
                    let error = ActionError::unavailable("The Agent is not reachable right now.");
                    self.project.refuse(CloneField::Parent.refuses(error), effects);
                }
            }
            ThreadAction::ToggleProjectBrowse => {
                if self.project.browse_open {
                    self.project.close_browser();
                } else if self.state.configured() && self.state.connected() && !self.project.saving {
                    self.project.start_browsing(effects);
                } else {
                    self.project.error = Some("The Agent is not reachable right now.".into());
                }
            }
            ThreadAction::BrowseProjectDir(dir) => {
                if self.state.configured()
                    && self.state.connected()
                    && self.project.browse_open
                    && !self.project.browse_loading
                    && !self.project.saving
                {
                    self.project.error = None;
                    self.project.browse_loading = true;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs {
                        path: Some(dir),
                        exact: true,
                    }));
                }
            }
            ThreadAction::UseProjectFolder(folder) if matches!(self.project.panel, ProjectPanel::Recover { .. }) => {
                if !self.project.can_use_folder() || self.project.browse_dir.as_ref() != Some(&folder) {
                    return false;
                }
                self.project.review_folder(folder, effects);
            }
            ThreadAction::UseProjectFolder(folder) if self.project.choosing_parent => {
                if !self.project.can_use_folder() || self.project.browse_dir.as_ref() != Some(&folder) {
                    return false;
                }
                self.project.use_parent(&mut self.state, &folder, effects);
            }
            ThreadAction::UseProjectFolder(folder) => {
                if !self.project.can_use_folder() || self.project.browse_dir.as_ref() != Some(&folder) {
                    return false;
                }
                self.project.place = None;
                self.project.error = None;
                self.state.clear_error();
                self.project.folder = folder;
                self.project.confirm(&mut self.state, effects);
            }
            ThreadAction::ConfirmMakeProject => self.project.confirm(&mut self.state, effects),
            ThreadAction::AskDelete => {
                let Some(thread) = self.state.thread() else {
                    return false;
                };
                self.review_delete(thread.into());
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::AskDeleteThread(thread) => {
                self.review_delete(thread);
                self.shares.close_share_menu_keeping_its_target();
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::CancelDelete => {
                self.in_hand.cancel_delete();
                effects.push(AgentEffect::Focus(self.resting_focus()));
            }
            ThreadAction::Archive => {
                self.in_hand.cancel_delete();
                if let Some(thread) = self.state.thread() {
                    self.end_thread(thread.into(), false, effects);
                }
            }
            ThreadAction::Delete => {
                let Some(thread) = self.in_hand.delete_target().cloned() else {
                    return false;
                };
                self.end_thread(thread, true, effects);
                self.in_hand.cancel_delete();
                effects.push(AgentEffect::Focus(self.resting_focus()));
            }
            ThreadAction::ArchiveThread(thread) => self.end_thread(thread, false, effects),
            ThreadAction::AnswerClosing { thread, revision, end } => {
                let row = self.state.threads().iter().find(|row| row.thread == thread);
                let Some(closing) = row
                    .and_then(|row| row.closing.as_ref())
                    .filter(|closing| self.state.connected() && (!end || closing.revision == revision))
                else {
                    return false;
                };
                if end && closing.project.is_none() && self.state.thread() == Some(thread.as_str()) {
                    self.state.begin_ending_windows();
                } else {
                    self.state.clear_error();
                }
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::AnswerClosing {
                    thread,
                    revision,
                    end,
                }));
                effects.push(AgentEffect::Focus(self.resting_focus()));
            }
            ThreadAction::Rename { thread, title } => {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                let named = self
                    .state
                    .threads()
                    .iter()
                    .find(|t| t.thread == thread)
                    .map(|t| t.title.as_str());
                if title.is_empty() {
                    self.state.show_error("A thread's title cannot be empty.");
                } else if named != Some(title.as_str()) && self.state.configured() {
                    if let Some(previous) = named.filter(|name| !name.is_empty()) {
                        self.in_hand.organization.pending(Undo::Rename {
                            thread: thread.clone(),
                            previous: previous.into(),
                            title: title.clone(),
                        });
                    }
                    self.state.clear_error();
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Rename { thread, title }));
                }
            }
            ThreadAction::RegenerateTitle(thread) => {
                if self.state.configured() {
                    self.state.clear_error();
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RegenerateTitle { thread }));
                }
            }
            ThreadAction::MarkUnread(thread) => {
                if self.state.configured() {
                    if self.state.thread() == Some(thread.as_str()) {
                        self.in_hand.keep_unread(thread.clone());
                    }
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::MarkUnread {
                        thread,
                        unread: true,
                    }));
                }
            }
            ThreadAction::Copy { thread, what } => match what {
                CopyWhat::Id => effects.push(AgentEffect::Copy(thread)),
                CopyWhat::Path => {
                    let folder = self
                        .state
                        .threads()
                        .iter()
                        .find(|t| t.thread == thread)
                        .map(|t| t.cwd.clone())
                        .filter(|cwd| !cwd.is_empty());
                    match folder {
                        Some(folder) => effects.push(AgentEffect::Copy(folder)),
                        None => self.state.show_error("This thread has no folder to copy."),
                    }
                }
                CopyWhat::Thread => {
                    if self.state.configured() {
                        self.state.clear_error();
                        self.in_hand.copy_asked(thread.clone());
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Transcript { thread }));
                    }
                }
            },
            ThreadAction::CheckDelivery(key) => {
                if !self.composer.retry_receipt(&mut self.state, Some(&key), effects) {
                    return false;
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
                return true;
            }
            ThreadAction::Unqueue(id) => {
                if self.state.configured()
                    && self.state.connected()
                    && self.state.turns().iter().any(|turn| {
                        turn.queued
                            .iter()
                            .any(|q| q.id == id && q.state == crowbar_protocol::lever::QueuedState::Queued)
                    })
                    && let Some(thread) = self.state.thread().map(str::to_string)
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Unqueue {
                        thread,
                        queued: id,
                    }));
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::EndWait(wait) => {
                if self.state.configured() {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::EndWait { wait }));
                }
            }
            ThreadAction::Act(id) => self.unfolded.toggle_act(id),
            ThreadAction::ActWhole(id) => self.unfolded.toggle_whole_act(id),
            ThreadAction::RequestWhole(id) => self.unfolded.toggle_whole_request(id),
            ThreadAction::WorkBurst(key) => {
                let target_id = key.strip_prefix("burst:");
                let turn_opened = target_id
                    .and_then(|id| self.state.turns().iter().find(|t| t.acts.iter().any(|a| a.id == id)))
                    .is_some_and(|t| self.unfolded.opened_turns.contains(&t.turn));
                self.unfolded.toggle_burst(key, turn_opened);
            }
            ThreadAction::Thought(id) => self.unfolded.toggle_thought(id),
            ThreadAction::Brief(place) => self.unfolded.toggle_brief(place),
            ThreadAction::BriefWhole(place) => self.unfolded.toggle_whole_brief(&place),
            ThreadAction::ReadThought { thread, turn, thought } => {
                if self.state.thread() != Some(&thread) || self.state.list_view() || !self.state.connected() {
                    return false;
                }
                let Some(offset) = self
                    .state
                    .turns()
                    .iter()
                    .find(|t| t.turn == turn)
                    .and_then(|t| t.thoughts.iter().find(|th| th.id == thought))
                    .and_then(crate::agent::Thought::next_offset)
                else {
                    return false;
                };
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadThought {
                    thread,
                    turn,
                    thought,
                    offset,
                }));
            }
            ThreadAction::OpenGeneratedImage(request) => {
                let Some(started) = self.begin_launch(&request.thread, &request.id) else {
                    return false;
                };
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::OpenGeneratedImage {
                    request,
                    started,
                }));
            }
            ThreadAction::OpenVideo(request) => {
                let Some(started) = self.begin_launch(&request.thread, &request.id) else {
                    return false;
                };
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::OpenVideo {
                    request,
                    started,
                }));
            }
            ThreadAction::ReadAct {
                thread,
                turn,
                act,
                subagent,
            } => {
                if self.state.thread() != Some(&thread) || self.state.list_view() || !self.state.connected() {
                    return false;
                }
                let target = self.state.turns().iter().find(|t| t.turn == turn).and_then(|t| {
                    if let Some(sub_id) = subagent.as_deref() {
                        t.subagents
                            .iter()
                            .find(|s| s.id == sub_id)
                            .and_then(|s| s.acts.iter().find(|a| a.id == act))
                    } else {
                        t.acts.iter().find(|a| a.id == act)
                    }
                });
                let Some(offset) = target
                    .filter(|a| !a.is_share_read())
                    .and_then(crate::agent::Act::next_detail_offset)
                else {
                    return false;
                };
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadAct {
                    thread,
                    turn,
                    act,
                    subagent,
                    offset,
                }));
            }
            ThreadAction::Context(turn) => self.unfolded.toggle_context(turn),
            ThreadAction::UndoFiles(action) => {
                if !self.unfolded.undo_files(&self.state, action, effects) {
                    return false;
                }
            }
            ThreadAction::ChangeView => {
                if self.unfolded.changes.as_ref().is_some_and(OpenChanges::applying) {
                    return false;
                }
                if self.unfolded.changes.take().is_some() {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                } else {
                    let target = self.state.thread().and_then(|thread| {
                        self.state
                            .change_turns()
                            .rev()
                            .find(|t| t.changes.is_some_and(|s| s.files > 0))
                            .or_else(|| self.state.change_turns().next_back())
                            .map(|turn| (thread.to_owned(), turn.turn))
                    });
                    if let Some((thread, turn_no)) = target
                        && let Some(command) = self.unfolded.toggle_changes(&self.state, thread, turn_no, None)
                    {
                        self.unfolded.pending_subagent = None;
                        if let Some(closed) = self.unfolded.open_subagent.take() {
                            self.clear_closed_subagent_ask(&closed);
                            self.sync_pending_question(effects);
                        }
                        effects.push(AgentEffect::SendLeverCommand(command));
                    }
                }
            }
            ThreadAction::Changes { thread, turn, file } => {
                let opening = self.unfolded.changes.is_none();
                if let Some(command) = self.unfolded.toggle_changes(&self.state, thread, turn, file) {
                    effects.push(AgentEffect::SendLeverCommand(command));
                }
                if opening && self.unfolded.changes.is_some() {
                    self.unfolded.pending_subagent = None;
                    if let Some(closed) = self.unfolded.open_subagent.take() {
                        self.clear_closed_subagent_ask(&closed);
                        self.sync_pending_question(effects);
                    }
                    effects.push(AgentEffect::Focus(FocusTarget::Surface));
                }
            }
            ThreadAction::Subagent(id) => {
                if self.state.find_subagent(&id).is_none() {
                    return false;
                }
                self.unfolded.pending_subagent = None;
                let previous = self.unfolded.open_subagent.clone();
                self.unfolded.toggle_subagent(id);
                if previous != self.unfolded.open_subagent {
                    if let Some(closed) = previous.as_deref() {
                        self.clear_closed_subagent_ask(closed);
                    }
                    self.sync_open_subagent_ask();
                    self.sync_pending_question(effects);
                }
                effects.push(AgentEffect::Focus(if self.unfolded.open_subagent.is_some() {
                    FocusTarget::Surface
                } else {
                    FocusTarget::Composer
                }));
            }
            ThreadAction::OpenParentSubagent { parent, subagent } => {
                if !self.state.connected() || parent.is_empty() {
                    return false;
                }
                if self.state.thread() == Some(parent.as_str()) && !self.state.list_view() {
                    if self.state.find_subagent(&subagent).is_none() {
                        return false;
                    }
                    self.unfolded.pending_subagent = None;
                    self.unfolded.changes = None;
                    let previous = self.unfolded.open_subagent.clone();
                    self.unfolded.open_subagent = Some(subagent);
                    if previous != self.unfolded.open_subagent {
                        if let Some(closed) = previous.as_deref() {
                            self.clear_closed_subagent_ask(closed);
                        }
                        self.sync_open_subagent_ask();
                        self.sync_pending_question(effects);
                    }
                    effects.push(AgentEffect::Focus(FocusTarget::Surface));
                } else {
                    self.open_thread(parent.clone(), effects);
                    self.unfolded.pending_subagent = Some(super::unfolded::PendingSubagent {
                        thread: parent,
                        subagent,
                        requested_before: None,
                    });
                }
            }
            ThreadAction::CloseSubagent => {
                self.unfolded.pending_subagent = None;
                let previous = self.unfolded.open_subagent.clone();
                if !self.unfolded.close_subagent() {
                    return false;
                }
                if let Some(closed) = previous.as_deref() {
                    self.clear_closed_subagent_ask(closed);
                    self.sync_pending_question(effects);
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::AskRetry(turn) => {
                let asks = self.state.retry_offer(turn).is_some_and(|offer| offer.ask.is_some());
                if !asks {
                    return false;
                }
                let choice = self
                    .unfolded
                    .retry
                    .take()
                    .filter(|retry| retry.turn == turn && retry.stage == RetryStage::Sent)
                    .map_or(RetryChoice::Now, |retry| retry.choice);
                self.unfolded.retry = Some(PendingRetry {
                    turn,
                    choice,
                    repeat: false,
                    stage: RetryStage::Ask,
                });
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::CancelRetry => {
                if self.unfolded.retry.take().is_some() {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::ContinueTurn(turn) => {
                if self.state.retry_offer(turn).is_none() || !self.composer.current_draft.trim().is_empty() {
                    return false;
                }
                self.unfolded.retry = None;
                self.set_composer_text(CONTINUE_MESSAGE, effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::RetryTurn { turn, repeat } => {
                let choice = if repeat {
                    let Some(pending) = self
                        .unfolded
                        .retry
                        .as_ref()
                        .filter(|pending| pending.turn == turn && pending.stage == RetryStage::Ask)
                    else {
                        return false;
                    };
                    pending.choice.clone()
                } else {
                    RetryChoice::Now
                };
                if !self.retry(turn, choice, repeat, false, effects) {
                    return false;
                }
            }
            ThreadAction::RetryChoice(turn, choice) => {
                let repeat =
                    self.unfolded.retry.as_ref().is_some_and(|pending| {
                        pending.turn == turn && pending.stage == RetryStage::Pick && pending.repeat
                    });
                if !self.retry(turn, choice, repeat, false, effects) {
                    return false;
                }
            }
            ThreadAction::ConfirmRetryMove(turn) => {
                let Some(pending) = self
                    .unfolded
                    .retry
                    .as_ref()
                    .filter(|pending| pending.turn == turn && pending.stage == RetryStage::Confirm)
                else {
                    return false;
                };
                if !self.retry(turn, pending.choice.clone(), pending.repeat, true, effects) {
                    return false;
                }
            }
            ThreadAction::AskRepeat(request) => {
                if !matches!(
                    request.action,
                    crowbar_protocol::lever::RecoveryAction::SendAgain { .. }
                ) || self.stopping_threads().contains(&request.thread)
                    || !self.in_hand.child.can_recover(&self.state, &request)
                {
                    return false;
                }
                self.in_hand.child.repeat = Some(request);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::CancelRepeat => {
                if self.in_hand.child.repeat.take().is_some() {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::RecoverTasks(request) => {
                if self.stopping_threads().contains(&request.thread)
                    || !self.in_hand.child.recover(&self.state, request, effects)
                {
                    return false;
                }
                self.state.clear_error();
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::AskPromotion(thread) => {
                if self.state.thread() != Some(&thread) || self.state.list_view() || !self.state.connected() {
                    return false;
                }
                let Some(source) = self.state.promotion_source() else {
                    return false;
                };
                self.in_hand.child.promotion = Some(source.to_owned());
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::ConfirmPromotion(thread) => {
                if self.state.thread() != Some(&thread) || !self.confirm_promotion() {
                    return false;
                }
                let Some(source) = self.in_hand.child.promotion.take() else {
                    return false;
                };
                let command = if self.state.side().is_some() {
                    AgentCommand::PromoteSide { thread, parent: source }
                } else {
                    AgentCommand::Promote { thread, task: source }
                };
                effects.push(AgentEffect::SendLeverCommand(command));
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::CancelPromotion => {
                if self.confirm_promotion() {
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
                self.in_hand.child.promotion = None;
            }
            ThreadAction::Guidance { thread, show } => match show {
                ShowGuidance::Hidden => self.fetches.hide_guidance(&thread),
                _ if matches!(self.fetches.guidance(&thread), Some(GuidanceRead::Ready { .. })) => {
                    self.fetches
                        .show_all_guidance(&thread, show == ShowGuidance::Everything);
                }
                _ if self.state.connected() => self.fetches.ask_guidance(thread, effects),
                _ => return false,
            },
            ThreadAction::TaskDetails(thread) => {
                if !self.open_assignment(&thread) {
                    return false;
                }
                let child = &mut self.in_hand.child;
                child.details = !child.details;
                if child.details {
                    effects.push(AgentEffect::ScrollToBottom);
                    if !child.checking {
                        child.check(&self.state, effects);
                    }
                }
            }
            ThreadAction::CopyRevision(thread) => {
                if !self.open_assignment(&thread) {
                    return false;
                }
                let Some(revision) = self
                    .in_hand
                    .child
                    .evidence
                    .as_ref()
                    .and_then(|r| r.assigned.source.as_ref())
                    .and_then(|s| s.revision.as_ref())
                else {
                    return false;
                };
                effects.push(AgentEffect::Copy(revision.clone()));
            }
            ThreadAction::CheckEvidence(thread) => {
                if !self.open_assignment(&thread) || self.in_hand.child.checking {
                    return false;
                }
                self.in_hand.child.check(&self.state, effects);
            }
            ThreadAction::DraftRecheck(thread) => {
                if !self.open_assignment(&thread)
                    || self.confirm_promotion()
                    || !self.state.can_send()
                    || self.state.can_stop()
                    || self.composer.has_current_content(&self.state)
                    || !self.composer.current_draft.is_empty()
                    || !self.asks.queue(&self.state).is_empty()
                {
                    return false;
                }
                let Some(record) = self.in_hand.child.evidence.as_ref().filter(|e| !e.outcome.is_active()) else {
                    return false;
                };
                let draft = RecheckDraft {
                    task: record.task.clone(),
                    original: child::recheck_message(&self.state, record),
                };
                self.set_composer_text(draft.original.clone(), effects);
                self.composer.rechecks.insert(thread, draft);
                effects.push(AgentEffect::ScrollToBottom);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::ClearRecheck(thread) => {
                if self.state.sending()
                    || self.state.thread() != Some(thread.as_str())
                    || self.state.list_view()
                    || !self.asks.queue(&self.state).is_empty()
                    || !self
                        .composer
                        .rechecks
                        .get(&thread)
                        .is_some_and(|draft| draft.original == self.composer.current_draft)
                {
                    return false;
                }
                self.set_composer_text("", effects);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::OpenOrigin { thread, point } => {
                if self.state.thread() == Some(&thread) && !self.state.list_view() {
                    if !self.state.connected() {
                        return false;
                    }
                    effects.push(AgentEffect::ResetScroll);
                } else if !self.state.listed(true).any(|row| row.thread == thread)
                    || !self.apply_action(ThreadAction::Open(thread.clone()), effects)
                {
                    return false;
                }
                self.read_turn(thread, point.turn, Some(point.message), effects);
            }
            ThreadAction::OpenAssignment { thread, turn } => {
                if self.state.thread() == Some(&thread) && !self.state.list_view() {
                    if !self.state.connected() {
                        return false;
                    }
                    effects.push(AgentEffect::ResetScroll);
                } else if !self.apply_action(ThreadAction::Open(thread.clone()), effects) {
                    return false;
                }
                self.in_hand.child.details = false;
                self.read_turn(thread, turn, None, effects);
            }
            ThreadAction::TaskSource { child, target } => {
                if !self.open_assignment(&child) || !self.state.connected() {
                    return false;
                }
                let (thread, turn) = if target == TaskPlace::Parent {
                    let Some(link) = self.state.visible_parent() else {
                        return false;
                    };
                    let target = (link.thread.clone(), link.turn);
                    if !self.apply_action(ThreadAction::Open(target.0.clone()), effects) {
                        return false;
                    }
                    target
                } else {
                    let Some(record) = self.in_hand.child.evidence.as_ref() else {
                        return false;
                    };
                    let turn = if target == TaskPlace::Answer {
                        child::recheck_target(record).turn
                    } else {
                        record.assigned.turn
                    };
                    effects.push(AgentEffect::ResetScroll);
                    (child, turn)
                };
                if target == TaskPlace::Answer {
                    self.in_hand.child.details = false;
                    self.unfolded.opened_turns.remove(&turn);
                    self.unfolded.expanded_context.remove(&turn);
                } else {
                    self.unfolded.opened_turns.insert(turn);
                    if let Some(t) = self.state.turns().iter().find(|t| t.turn == turn) {
                        for act in &t.acts {
                            self.unfolded.collapsed_bursts.remove(&format!("burst:{}", act.id));
                        }
                    }
                    self.unfolded.expanded_context.insert(turn);
                }
                self.read_turn(thread, turn, None, effects);
            }
            ThreadAction::ReadAnswer { thread, turn } => {
                if !self.open_assignment(&thread) || !self.state.connected() {
                    return false;
                }
                let Some(offset) = self
                    .state
                    .turns()
                    .iter()
                    .find(|t| t.turn == turn)
                    .and_then(crate::agent::Turn::next_answer_offset)
                else {
                    return false;
                };
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::ReadAnswer {
                    thread,
                    turn,
                    offset,
                }));
            }
            ThreadAction::LoadHistory(link) => {
                if !self.visiting_history()
                    || !self.state.connected()
                    || !self.state.needs_history(&link)
                    || !self.can_open_from_launcher()
                {
                    return false;
                }
                self.state.begin_loading();
                self.state.asked_to_open(&link.thread);
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::LoadHistory(link.thread)));
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::EarlierTurns => {
                let (Some(thread), Some(before)) = (self.state.thread(), self.state.earlier_before()) else {
                    return false;
                };
                if !self.state.connected() {
                    return false;
                }
                if let Some(view) = &mut self.unfolded.changes {
                    view.request_previous();
                }
                effects.push(AgentEffect::SendLeverCommand(AgentCommand::EarlierTurns {
                    thread: thread.to_owned(),
                    before,
                }));
            }
            ThreadAction::Waits => {
                if self.pending_ask().is_some_and(|ask| !ask.collapsed) {
                    self.asks.toggle_collapsed(&self.state, effects);
                    self.unfolded.waits_folded = false;
                } else {
                    self.unfolded.waits_folded = !self.unfolded.waits_folded;
                }
            }
            ThreadAction::ToggleLiveFooter(turn) => {
                if !self.unfolded.collapsed_live_footers.remove(&turn) {
                    self.unfolded.collapsed_live_footers.insert(turn);
                }
            }
            ThreadAction::ToggleSubagentFooter(id) => self.unfolded.toggle_subagent_footer(id),
            ThreadAction::StopSubagent(target) => {
                return self.unfolded.showing_subagent(&self.state) == Some(&target.id)
                    && self.unfolded.subagent_drafts.send(&self.state, target, false, effects);
            }
            ThreadAction::MessageSubagent(target) => {
                return self.unfolded.showing_subagent(&self.state) == Some(&target.id)
                    && self.unfolded.subagent_drafts.send(&self.state, target, true, effects);
            }
            ThreadAction::StopRunning(id) => {
                if self.state.can_stop()
                    && let Some(thread) = self.state.thread().map(str::to_owned)
                    && self.state.background_commands().any(|(_, act)| act.id == id)
                {
                    self.send_stop(AgentCommand::StopCommand { thread, act: id }, effects);
                }
            }
            ThreadAction::StopWaitingChild(thread) => {
                let can_stop = self.state.can_stop_listed(&thread)
                    || self
                        .state
                        .active_tasks()
                        .any(|task| task.child.as_ref().is_some_and(|c| c.thread == thread));
                if self.state.connected() && can_stop {
                    self.stop_work(thread, None, effects);
                }
            }
            ThreadAction::StopWaitingTurn | ThreadAction::DismissLaunch(_) => return false,
            ThreadAction::HeaderMenu => {
                self.unfolded.header_menu = !was_header_menu && self.state.thread_options_available();
                if self.unfolded.header_menu {
                    self.shares.close_share_menu();
                }
            }
            ThreadAction::SignIn(chosen) => {
                if self.state.connected()
                    && !self.state.no_harness()
                    && let Some(id) = match chosen {
                        Some(id) => self.state.can_sign_in_to(&id).then_some(id),
                        None => self.state.sign_in_instance().map(str::to_owned),
                    }
                {
                    self.state.begin_sign_in();
                    effects.push(AgentEffect::AgentKeyboard(false));
                    effects.push(AgentEffect::LaunchSignIn(Some(id)));
                }
            }
            ThreadAction::OpenSettings { page } => {
                self.state.clear_error();
                effects.push(AgentEffect::AgentKeyboard(false));
                effects.push(AgentEffect::LaunchSettings { page });
            }
            ThreadAction::ToggleShareMenu => self.shares.toggle_share_menu(&mut self.state),
            ThreadAction::PickClipboardShare(mode) => self.shares.pick_clipboard_share(&mut self.state, mode, effects),
            ThreadAction::ClearClipboardShare => self.shares.clear_clipboard_share(&mut self.state, effects),
            ThreadAction::ClearDesktopSoundShare => self.shares.clear_desktop_sound_share(&mut self.state, effects),
            ThreadAction::ToggleVisualShareMenu => self.shares.toggle_visual_share_menu(&mut self.state, &self.desktop),
            ThreadAction::SelectVisualTarget(target) => {
                self.shares.select_visual_target(&mut self.state, &self.desktop, target);
            }
            ThreadAction::PickVisualShare { target, scope } => {
                self.shares
                    .pick_visual_share(&mut self.state, &self.desktop, target, scope, effects);
            }
            ThreadAction::ClearVisualShare => self.shares.clear_visual_share(&mut self.state, effects),
            ThreadAction::RevokeVisualAllowance(target) => {
                self.shares.revoke_visual_allowance(&mut self.state, target, effects);
            }
            ThreadAction::ToggleUseShareMenu => self.shares.toggle_use_share_menu(&mut self.state, &self.desktop),
            ThreadAction::PickUseShare { target, scope } => {
                self.shares
                    .pick_use_share(&mut self.state, &self.desktop, target, scope, effects);
            }
            ThreadAction::ClearUseShare => self.shares.clear_use_share(&mut self.state, effects),
            ThreadAction::RevokeUseShare(target) => self.shares.revoke_use_share(&mut self.state, target, effects),
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
        true
    }

    pub(super) fn choose_launch_destination(
        &mut self,
        message: String,
        inline: Option<std::ops::Range<usize>>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if !self.can_open_project_panel() || self.project_form_open() || !self.state.configured() {
            return;
        }
        self.shares.close_share_menu();
        self.fetches.picker_put_away();
        self.state.clear_error();
        self.project.open(
            ProjectPanel::Launch {
                message: (!message.is_empty()).then(|| message.into()),
                inline: inline.map(|range| (self.current_draft().into(), range)),
            },
            effects,
        );
        effects.push(AgentEffect::NotifyDrawer);
    }

    fn launch_in(
        &mut self,
        project: Option<Box<crowbar_protocol::lever::ProjectSummary>>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let ProjectPanel::Launch { message, inline } = &self.project.panel else {
            return;
        };
        if !self.can_open_project_panel() || self.in_hand.launch.blocker().is_some() {
            return;
        }
        if let Some(selected) = project.as_deref()
            && self
                .project
                .destination(selected)
                .is_none_or(|current| current.name != selected.name || current.start != selected.start)
        {
            self.project.error = Some("The project changed. Choose the destination again.".into());
            return;
        }
        let Some(key) = self.composer.operation_key() else {
            self.project.error = Some("Could not save a launch key. Check local storage and try again.".into());
            return;
        };
        let choices = if self.state.thread().is_none() {
            self.state.draft_picks()
        } else {
            Default::default()
        };
        let switches = if self.state.thread().is_none() {
            self.state.switches_to_send()
        } else {
            Default::default()
        };
        let request = Box::new(crowbar_protocol::lever::LaunchThread {
            project: project.as_ref().map(|p| p.id.clone()),
            plain_talk: project.is_none(),
            instance: choices.instance,
            model: choices.model,
            effort: choices.effort,
            switches: Some(switches),
            mode: choices.mode,
            message: message.as_deref().map(str::to_owned),
            request_id: Some(key),
            ..Default::default()
        });
        if let Some((original, range)) = inline {
            if original.as_ref() == self.current_draft() {
                self.replace_command(range.clone(), "", effects);
            }
        } else {
            self.set_composer_text("", effects);
        }
        self.project.close();
        self.in_hand
            .launch
            .start(request, project, self.current_draft_key(), effects);
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    fn restore_destination(
        &mut self,
        destination: ThreadAction,
        input: Option<Box<UnsentThreadDraft>>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if matches!(destination, ThreadAction::New | ThreadAction::NewInProject(_))
            && let Some(saved) = input
        {
            if self.project.draft_in_archive(&saved) {
                return self.apply_action(ThreadAction::List, effects);
            }
            self.composer.forget_blank(&saved.id);
            self.open_draft(*saved, effects);
            self.reconcile_ui(effects);
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            return true;
        }
        let returned = self.apply_action(destination, effects);
        if returned
            && let Some(saved) = input
            && self.state.thread().is_none()
            && !self.state.list_view()
            && self.current_draft_key() == saved.id
            && self.current_draft().is_empty()
        {
            self.set_composer_text(saved.text, effects);
            self.reconcile_ui(effects);
        }
        returned
    }

    fn open_draft(&mut self, saved: UnsentThreadDraft, effects: &mut Vec<AgentEffect>) {
        self.composer.put_away_blank(&self.state);
        self.asks.put_away(&mut self.composer.drafts);
        self.in_hand.leave_thread();
        self.shares.close_share_menu();
        self.project.close();
        self.shares.clear_new_thread_shares();
        self.composer.sticky_quote_target = None;
        self.composer.notices = Default::default();
        self.state.select_thread(None);
        self.in_hand.wait_until_opened();
        if self.state.configured() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread: None }));
        }
        self.composer.restore_selection(&mut self.state, &saved);
        if let Some(side) = &saved.side {
            self.in_hand.child.open_side(&side.thread, effects);
        }
        let draft = self.composer.drafts.get(&saved.id).cloned().unwrap_or(saved.text);
        self.set_composer_text(draft, effects);
        self.sync_pending_question(effects);
        self.unfolded.fold_all();
        self.fetches.forget_commands();
        self.slash_menu.provider = None;
        self.slash_menu.effort_after = None;
        effects.push(AgentEffect::ResetScroll);
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
    }

    fn new_draft(
        &mut self,
        project: Option<crowbar_protocol::lever::ProjectSummary>,
        launcher_prompt: Option<String>,
        effects: &mut Vec<AgentEffect>,
    ) {
        let recheck_at_home =
            self.state.last_model().is_some() && (self.state.cwd().is_some() || !self.project.saved.is_empty());
        self.composer.put_away_blank(&self.state);
        self.asks.put_away(&mut self.composer.drafts);
        self.in_hand.leave_thread();
        self.shares.close_share_menu();
        self.project.close();
        self.shares.clear_new_thread_shares();
        let blank = if launcher_prompt.is_some() {
            None
        } else {
            self.composer.blank_for(project.as_ref())
        };
        let id = blank
            .as_ref()
            .map_or_else(|| self.composer.allocate_unsent(), |d| d.id.clone());
        self.composer.active_unsent = Some(id);
        self.composer.sticky_quote_target = None;
        self.composer.notices = Default::default();
        self.state.select_thread(None);
        self.in_hand.wait_until_opened();
        if self.state.configured() {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread: None }));
        }
        if project.is_some()
            || (recheck_at_home && !self.state.needs_first_run_card())
            || (launcher_prompt.is_none() && (!self.state.connected() || self.state.needs_first_run_card()))
        {
            self.state.choose_destination(project);
        }
        if let Some(blank) = blank {
            self.state.restore_new_thread_pick(
                blank.instance.as_deref(),
                blank.inherited_instance,
                blank.model.as_deref(),
                blank.mode,
                blank.effort,
                blank.switches,
            );
        }
        self.set_composer_text(launcher_prompt.unwrap_or_default(), effects);
        self.sync_pending_question(effects);
        self.unfolded.fold_all();
        self.fetches.forget_commands();
        self.slash_menu.provider = None;
        self.slash_menu.effort_after = None;
        effects.push(AgentEffect::ResetScroll);
    }

    pub(super) fn open_side(
        &mut self,
        text: Option<String>,
        quote: Option<SideQuote>,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if self.project.saving || self.confirm_delete() || self.confirm_promotion() || self.state.is_busy() {
            return false;
        }
        let Some(source) = self.state.side_source() else {
            self.state.show_error(self.state.side_refusal());
            effects.extend([AgentEffect::SyncAgentView, AgentEffect::NotifyDrawer]);
            return false;
        };
        if text.is_some() {
            self.set_composer_text("", effects);
        }
        let id = self.composer.allocate_unsent();
        self.composer.unsent_threads.insert(
            0,
            UnsentThreadDraft::for_side(id.clone(), source, text.unwrap_or_default()),
        );
        if !self.apply_action(ThreadAction::OpenDraft(id), effects) {
            return false;
        }
        if let Some(quote) = quote {
            self.stage_side_quote(quote, effects);
        }
        true
    }

    fn stage_side_quote(&mut self, quote: SideQuote, effects: &mut Vec<AgentEffect>) {
        let target = match self.composer.quote_target_in_view(&self.state) {
            Some(target) => target,
            None => self.composer.new_draft_in_view(),
        };
        if let Err(message) = self.composer.add_quote_to_target(
            &self.state,
            super::types::NewStagedQuote {
                target,
                preview: quote.preview,
                markdown: quote.markdown,
                is_code: quote.is_code,
                code_language: quote.code_language,
                comment: String::new(),
                source: quote.place.map(super::types::QuoteSource::from_thread),
                images: Vec::new(),
                set_sticky: false,
            },
        ) {
            return self.refuse(message.into(), effects);
        }
        self.asks.sync_composer_placeholder(&self.state, true, effects);
        effects.extend([AgentEffect::Focus(FocusTarget::Composer), AgentEffect::RefreshWindows]);
    }

    pub(super) fn show_visited_thread(&mut self, source: ThreadSource, effects: &mut Vec<AgentEffect>) {
        let before_list = self.in_hand.before_list.take();
        self.show_thread(source, true, effects);
        self.in_hand.before_list = before_list;
    }

    pub(super) fn show_thread(&mut self, source: ThreadSource, resumed: bool, effects: &mut Vec<AgentEffect>) {
        self.composer.put_away_blank(&self.state);
        self.asks.put_away(&mut self.composer.drafts);
        self.in_hand.leave_thread();
        self.shares.close_share_menu();
        self.composer.active_unsent = None;
        self.composer.sticky_quote_target = None;
        self.composer.notices = Default::default();
        self.state.select_thread(Some(source.thread().to_owned()));
        if let ThreadSource::Project { thread, project } = &source {
            self.fetches.reading_history = true;
            self.in_hand.conversation = Some((thread.clone(), project.clone()));
        }
        self.in_hand.wait_until_opened();
        if self.state.configured() {
            let command = match source {
                ThreadSource::Project { thread, project } if !resumed => {
                    self.state.asked_to_open(&thread);
                    AgentCommand::SelectConversation { thread, project }
                }
                ThreadSource::Conversation(thread) if !resumed => {
                    self.state.asked_to_open(&thread);
                    AgentCommand::Select { thread: Some(thread) }
                }
                _ => AgentCommand::RememberThread(source),
            };
            effects.push(AgentEffect::SendLeverCommand(command));
        }
        self.restore_thread_view(effects);
    }

    fn restore_thread_view(&mut self, effects: &mut Vec<AgentEffect>) {
        let draft = self
            .composer
            .drafts
            .get(&self.composer.active_key(&self.state))
            .cloned()
            .unwrap_or_default();
        self.set_composer_text(draft, effects);
        self.sync_pending_question(effects);
        self.unfolded.fold_all();
        self.fetches.forget_commands();
        self.slash_menu.provider = None;
        self.slash_menu.effort_after = None;
        effects.push(AgentEffect::ResetScroll);
        effects.push(AgentEffect::ScrollToBottom);
    }

    pub(super) fn read_turn(
        &mut self,
        thread: String,
        turn: u64,
        message: Option<crowbar_protocol::lever::ForkMessage>,
        effects: &mut Vec<AgentEffect>,
    ) {
        if message == Some(crowbar_protocol::lever::ForkMessage::Message) {
            self.unfolded.open_whole_brief(BriefPlace::Turn(turn));
        }
        self.in_hand.remember(
            thread,
            ReadingPlace {
                message,
                turn,
                offset: 0,
                distance: 8,
                height: 0,
                at_bottom: false,
                composer: false,
            },
        );
        self.in_hand.restore_history(&self.state, effects);
        effects.push(AgentEffect::Focus(FocusTarget::Surface));
    }

    fn previous_destination(&self, previous: &ThreadAction) -> Option<ThreadAction> {
        let thread = match previous {
            ThreadAction::Open(id) => id.as_str(),
            ThreadAction::OpenDraft(id) => {
                if let Some(sent) = self.composer.sent_destination(id) {
                    return self.previous_destination(&sent.open());
                }
                return self
                    .composer
                    .unsent_threads
                    .iter()
                    .any(|d| d.id == *id && !self.project.draft_in_archive(d))
                    .then(|| previous.clone());
            }
            ThreadAction::OpenConversation { project, thread } => {
                return self.matches_conversation(project, thread).then(|| previous.clone());
            }
            ThreadAction::NewInProject(id) => return self.project.get(id).map(|_| previous.clone()),
            ThreadAction::New => return Some(ThreadAction::New),
            _ => return None,
        };
        self.state
            .threads()
            .iter()
            .any(|t| !t.archived && t.thread == thread)
            .then(|| ThreadAction::Open(thread.to_owned()))
    }

    pub(super) fn list_destination(&self) -> Option<ThreadAction> {
        if !self.state.list_view()
            || !self.state.may_leave()
            || self.project.is_open()
            || self.project.saving
            || self.confirm_delete()
            || self.confirm_promotion()
        {
            return None;
        }
        self.previous_destination(&self.in_hand.before_list.as_ref()?.destination)
            .filter(|action| {
                !matches!(action, ThreadAction::Open(_) | ThreadAction::OpenConversation { .. })
                    || self.state.connected()
            })
    }

    fn current_origin(&self) -> Origin {
        if self.state.list_view() {
            return self
                .in_hand
                .before_list
                .clone()
                .unwrap_or_else(|| Origin::target(ThreadAction::List));
        }
        self.origin_at(self.current_destination())
    }

    fn current_destination(&self) -> ThreadAction {
        if let Some(thread) = self.state.thread() {
            return self.in_hand.conversation_for(thread).map_or_else(
                || ThreadAction::Open(thread.to_owned()),
                |project| ThreadAction::OpenConversation {
                    thread: thread.to_owned(),
                    project,
                },
            );
        }
        if let Some(id) = &self.composer.active_unsent
            && self.composer.unsent_threads.iter().any(|draft| draft.id == *id)
        {
            return ThreadAction::OpenDraft(id.clone());
        }
        self.state.draft_project().map_or(ThreadAction::New, |project| {
            ThreadAction::NewInProject(project.id.clone())
        })
    }

    fn origin_at(&self, destination: ThreadAction) -> Origin {
        Origin {
            destination,
            place: self.in_hand.place(&self.state),
            input: self.composer.unsaved_input(&self.state),
        }
    }

    pub(super) fn visit_origin(&self) -> Origin {
        self.in_hand
            .before_visit
            .as_ref()
            .map(Visit::first_origin)
            .cloned()
            .unwrap_or_else(|| self.current_origin())
    }

    pub(super) fn visit_history(
        &mut self,
        link: crowbar_protocol::lever::HistoryLink,
        source: &crate::agent::types::ResumedThread,
        effects: &mut Vec<AgentEffect>,
    ) {
        let list = self.state.list_view();
        let previous = if list {
            ThreadAction::List
        } else {
            self.current_destination()
        };
        let origin = self.origin_at(previous);
        let request = self.asks.place(&self.state);
        let keep = self.visiting_goal();
        let prior_visit = self
            .in_hand
            .before_visit
            .take()
            .filter(|visit| keep || matches!(visit, Visit::Activity(_) | Visit::Decision { .. }))
            .map(Box::new);
        self.project.close();
        self.show_visited_thread(ThreadSource::History(link.clone()), effects);
        self.asks.restore_place(request.as_ref(), &self.state, source);
        self.in_hand.before_visit = Some(Visit::Search {
            origin,
            previous: prior_visit,
            request,
            returning: None,
        });
        if let Some(point) = link.point {
            self.read_turn(link.thread, point.turn, Some(point.message), effects);
        } else {
            effects.push(AgentEffect::Focus(self.in_hand.focus(&self.state)));
        }
    }

    pub(super) fn search_origin(&self) -> Option<ThreadSource> {
        let Visit::Search {
            origin: Origin {
                destination: previous, ..
            },
            ..
        } = self.in_hand.before_visit.as_ref()?
        else {
            return None;
        };
        match self.previous_destination(previous)? {
            ThreadAction::Open(thread) => Some(ThreadSource::Returned(thread)),
            ThreadAction::OpenConversation { thread, project } => Some(ThreadSource::Project { thread, project }),
            _ => None,
        }
    }

    pub(crate) fn history_return(&self) -> Option<crowbar_protocol::lever::HistoryLink> {
        let origin = self.search_origin()?;
        let row = self.state.threads().iter().find(|row| row.thread == origin.thread())?;
        Some(crowbar_protocol::lever::HistoryLink {
            thread: row.thread.clone(),
            project: row.project.clone(),
            position: None,
            point: None,
        })
    }

    pub(super) fn can_follow_decision(&self, link: &DecisionLink) -> bool {
        self.state.connected()
            && self.can_open_desktop_target()
            && !self.confirm_delete()
            && !self.confirm_promotion()
            && !self.stopping_threads().contains(&link.thread)
            && self.state.decision_waits(link)
    }

    fn begin_decision(&mut self, link: DecisionLink, effects: &mut Vec<AgentEffect>) {
        if !self.can_follow_decision(&link) {
            return;
        }
        self.in_hand.opening_request = Some(link.clone());
        let command = match link.request() {
            Some(request) => AgentCommand::OpenRequest(request),
            None => AgentCommand::OpenDecision(link),
        };
        effects.push(AgentEffect::SendLeverCommand(command));
    }

    fn open_thread(&mut self, thread: String, effects: &mut Vec<AgentEffect>) {
        self.open_source(ThreadSource::Conversation(thread), effects);
    }

    pub(super) fn open_source(&mut self, source: ThreadSource, effects: &mut Vec<AgentEffect>) {
        self.project.close();
        self.show_thread(source, false, effects);
        self.asks.choose(None);
        effects.push(AgentEffect::Focus(self.in_hand.focus(&self.state)));
    }

    fn open_assignment(&self, thread: &str) -> bool {
        self.state.thread() == Some(thread) && self.state.task_parent().is_some() && !self.state.list_view()
    }

    fn retry(
        &mut self,
        turn: u64,
        choice: RetryChoice,
        repeat: bool,
        confirmed: bool,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        if self.state.sending() {
            return false;
        }
        let Some(offered) = self.state.retry_turn().filter(|offered| offered.turn == turn) else {
            return false;
        };
        let mut retry = SendRetry {
            turn,
            repeat,
            ..Default::default()
        };
        let stage = match &choice {
            RetryChoice::Now => RetryStage::Sent,
            RetryChoice::At(at) => {
                if self.state.retry_at(turn, crate::agent::types::unix_now()) != Some(*at) {
                    return false;
                }
                retry.at = Some(*at);
                RetryStage::Sent
            }
            RetryChoice::Choose => {
                if self.state.retry_harnesses().is_empty() {
                    return false;
                }
                RetryStage::Pick
            }
            RetryChoice::Move(target) => {
                if self
                    .state
                    .retry_destination(&target.instance, Some(&target.model))
                    .as_ref()
                    != Some(target)
                {
                    return false;
                }
                retry.move_to = Some(target.clone());
                if confirmed {
                    RetryStage::Sent
                } else {
                    RetryStage::Confirm
                }
            }
        };
        let stage = if !repeat && offered.retry.as_ref().is_some_and(|offer| offer.ask.is_some()) {
            RetryStage::Ask
        } else {
            stage
        };
        self.unfolded.retry = Some(PendingRetry {
            turn,
            choice,
            repeat,
            stage,
        });
        if stage != RetryStage::Sent {
            effects.push(AgentEffect::Focus(FocusTarget::Surface));
            return true;
        }
        let Some(thread) = self.state.thread().map(str::to_owned) else {
            return false;
        };
        let message = if offered.from_wait {
            String::new()
        } else {
            offered.message.clone()
        };
        let conversation = self.in_hand.conversation_for(&thread);
        let workspace = if conversation.is_some() {
            let Some(place) = self.conversation_workspace(effects) else {
                return false;
            };
            Some(place)
        } else {
            None
        };
        let scheduled = retry.at.is_some();
        let command = AgentCommand::Retry {
            expected_mode: conversation.as_ref().and_then(|_| self.state.shown_mode()),
            conversation,
            workspace,
            request: Some(if scheduled {
                self.state.begin_scheduling_retry(turn)
            } else {
                self.state.begin_sending(&message, None)
            }),
            thread,
            retry,
        };
        if scheduled {
            effects.push(AgentEffect::SendLeverCommand(command));
        } else {
            effects.push(self.dispatch(command, Vec::new(), false));
        }
        effects.push(AgentEffect::Focus(FocusTarget::Composer));
        true
    }

    pub(super) fn sync_stopping(&mut self, effects: &mut Vec<AgentEffect>) {
        if !self.state.list_view() && self.state.stopping(self.stopping_threads()) {
            effects.push(AgentEffect::ScrollToBottomIfNearBottom);
        }
        self.sync_pending_question(effects);
    }

    pub(super) fn stop_work(&mut self, thread: String, turn: Option<u64>, effects: &mut Vec<AgentEffect>) {
        if self.in_hand.child.repeat.as_ref().is_some_and(|r| r.thread == thread) {
            self.apply_action(ThreadAction::CancelRepeat, effects);
        }
        for owner in self.in_hand.stop(&self.state, &thread, turn, turn.is_none()) {
            self.composer.clear_secret_values(Some(owner));
        }
        self.send_stop(AgentCommand::Stop { thread, turn }, effects);
    }

    pub(super) fn withdraw_task(&mut self, thread: String, task: String, effects: &mut Vec<AgentEffect>) {
        let beside = self.in_hand.child.parent(&self.state);
        if [Some(&self.state), beside.as_deref()]
            .into_iter()
            .flatten()
            .any(|record| {
                record.thread() == Some(thread.as_str())
                    && record
                        .tasks()
                        .any(|member| member.id == task && member.waits_to_start() && !member.group_stopped)
            })
        {
            self.send_stop(AgentCommand::WithdrawTask { thread, task }, effects);
        }
    }

    pub(super) fn group_activity(
        &self,
        thread: String,
        group: String,
        action: crowbar_protocol::lever::GroupAction,
        effects: &mut Vec<AgentEffect>,
    ) {
        let beside = self.in_hand.child.parent(&self.state);
        let Some(record) = [Some(&self.state), beside.as_deref()]
            .into_iter()
            .flatten()
            .find(|record| record.thread() == Some(thread.as_str()))
        else {
            return;
        };
        let members = record.tasks().filter(|task| task.group == group);
        if TaskSummary::group_action(members) == Some(action) {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::GroupActivity {
                thread,
                group,
                action,
            }));
        }
    }

    pub(super) fn stop_group(&mut self, thread: String, group: String, effects: &mut Vec<AgentEffect>) {
        let beside = self.in_hand.child.parent(&self.state);
        let Some(record) = [Some(&self.state), beside.as_deref()]
            .into_iter()
            .flatten()
            .find(|record| record.thread() == Some(thread.as_str()))
        else {
            return;
        };
        let members = record.tasks().filter(|task| task.group == group);
        if members.clone().any(|task| task.group_stopped) || !members.clone().any(TaskSummary::can_stop_group) {
            return;
        }
        for task in members.filter(|task| task.active_and_attached()) {
            let Some(child) = &task.child else { continue };
            for owner in self.in_hand.stop(&self.state, &child.thread, Some(child.turn), true) {
                self.composer.clear_secret_values(Some(owner));
            }
        }
        if self
            .in_hand
            .child
            .repeat
            .as_ref()
            .is_some_and(|r| r.thread == thread && r.group == group)
        {
            self.apply_action(ThreadAction::CancelRepeat, effects);
        }
        self.send_stop(AgentCommand::StopGroup { thread, group }, effects);
    }

    fn send_stop(&mut self, command: AgentCommand, effects: &mut Vec<AgentEffect>) {
        effects.push(AgentEffect::SendLeverCommand(command));
        self.sync_stopping(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
        effects.push(AgentEffect::NotifyMarkOverlay);
        effects.push(AgentEffect::RefreshWindows);
    }

    pub(super) fn stop_turn(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.state.configured()
            && let Some(thread) = self.state.thread().map(str::to_string)
        {
            let all_work = self.project.goals().is_some_and(|goals| {
                goals.thread == thread
                    && (goals.unmatched_helpers > 0 || goals.session_jobs || self.state.subagent_working())
            });
            self.stop_work(thread, self.state.turn_to_stop().filter(|_| !all_work), effects);
        }
    }

    pub(crate) fn resting_focus(&self) -> FocusTarget {
        if self.state.list_view() || self.state.thread().is_none() {
            FocusTarget::Surface
        } else {
            self.in_hand.focus(&self.state)
        }
    }

    fn review_delete(&mut self, thread: String) {
        let moved = self
            .state
            .threads()
            .iter()
            .any(|row| row.thread == thread && row.moved_away)
            || self
                .project
                .paired()
                .and_then(|view| view.here())
                .is_some_and(|list| list.departure(&thread).is_some());
        self.project.close();
        self.in_hand.ask_delete(thread, moved);
    }

    fn end_thread(&mut self, thread: String, delete: bool, effects: &mut Vec<AgentEffect>) {
        let in_front = self.state.thread() == Some(thread.as_str());
        if !self.state.configured() || (delete && in_front && self.state.can_stop()) {
            return;
        }
        // Only the thread in front waits on Lever's answer to be shown.
        if in_front {
            self.state.begin_loading();
        } else {
            self.state.clear_error();
        }
        self.in_hand.organization.dismiss();
        let command = if delete && self.in_hand.deleting_moved_archive() {
            AgentCommand::DeleteMovedArchive(thread)
        } else {
            AgentCommand::Lifecycle { thread, delete }
        };
        effects.push(AgentEffect::SendLeverCommand(command));
    }

    fn undo_organization(&mut self, effects: &mut Vec<AgentEffect>) {
        let Some(undo) = self.in_hand.organization.take(&self.state, &self.project) else {
            return;
        };
        let command = match undo {
            Undo::Order(order) => {
                order.restore(&mut self.in_hand.history, &mut self.project.saved);
                return;
            }
            Undo::Discard(draft) => {
                self.composer.put_back(*draft);
                return;
            }
            undo if !self.state.connected() || self.project.saving => {
                self.in_hand.organization.remember(undo);
                return;
            }
            Undo::Finish {
                thread,
                turns,
                finished,
            } => AgentCommand::FinishThread {
                thread,
                turns,
                finished: !finished,
            },
            Undo::ArchiveThread(id) => AgentCommand::RestoreThread(id),
            Undo::ArchiveProject { project, archive } => {
                let request = self.project.saving_archive(&project);
                AgentCommand::RestoreProject {
                    project,
                    archive,
                    request,
                }
            }
            Undo::RemoveProject(project) => {
                let Some(identity) = project.folder_identities.get(&project.primary).cloned() else {
                    self.state
                        .show_error("Open Recover projects to check the original folder.");
                    return;
                };
                AgentCommand::RecoverProjectFolder(Box::new(crowbar_protocol::lever::RecoverProjectFolder {
                    project: project.id,
                    path: project.primary,
                    identity,
                    shared: Vec::new(),
                    action: crowbar_protocol::lever::FolderRecovery::TryAgain,
                }))
            }
            Undo::Rename { thread, previous, .. } => AgentCommand::Rename {
                thread,
                title: previous,
            },
            Undo::Label { restore, .. } => AgentCommand::UpdateProject(*restore),
        };
        self.state.clear_error();
        effects.push(AgentEffect::SendLeverCommand(command));
    }

    pub(super) fn sync_open_subagent_ask(&mut self) {
        let Some(sub_id) = self.unfolded.open_subagent.as_deref() else {
            return;
        };
        let Some(thread) = self.state.thread() else {
            return;
        };
        let chosen_belongs = self.asks.chosen.as_ref().is_some_and(|key| {
            !key.share
                && key.thread == thread
                && self.state.turns().iter().any(|turn| {
                    turn.turn == key.turn
                        && turn.requests.iter().any(|req| {
                            req.id == key.request
                                && req.subagent.as_deref() == Some(sub_id)
                                && matches!(
                                    request_view(&turn.state, req),
                                    RequestView::Waiting | RequestView::Sending(_)
                                )
                        })
                })
        });
        if chosen_belongs {
            return;
        }
        if let Some((turn_no, req_id)) = self.state.turns().iter().find_map(|turn| {
            turn.requests.iter().find_map(|req| {
                (req.subagent.as_deref() == Some(sub_id)
                    && matches!(
                        request_view(&turn.state, req),
                        RequestView::Waiting | RequestView::Sending(_)
                    ))
                .then(|| (turn.turn, req.id.clone()))
            })
        }) {
            self.asks.chosen = Some(RequestLink {
                thread: thread.to_owned(),
                turn: turn_no,
                request: req_id,
                share: false,
            });
        }
    }

    fn clear_closed_subagent_ask(&mut self, sub_id: &str) {
        let Some(thread) = self.state.thread() else {
            return;
        };
        let belongs_to_closed = self.asks.chosen.as_ref().is_some_and(|key| {
            !key.share
                && key.thread == thread
                && self.state.turns().iter().any(|turn| {
                    turn.turn == key.turn
                        && turn
                            .requests
                            .iter()
                            .any(|req| req.id == key.request && req.subagent.as_deref() == Some(sub_id))
                })
        });
        if belongs_to_closed {
            self.asks.chosen = None;
        }
    }
}
