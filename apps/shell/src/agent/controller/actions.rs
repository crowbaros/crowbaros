// SPDX-License-Identifier: MIT
use super::super::types::AgentCommand;
use super::*;

impl AgentController {
    /// Applies a `ThreadAction`. Returns `true` when it ran reconciliation and
    /// drawer notification, or `false` if it returned early without doing so.
    pub(super) fn apply_action(&mut self, action: ThreadAction, effects: &mut Vec<AgentEffect>) -> bool {
        let allowed_while_busy = matches!(
            action,
            ThreadAction::Act(_)
                | ThreadAction::ActWhole(_)
                | ThreadAction::Context(_)
                | ThreadAction::Acts(_)
                | ThreadAction::Subagent(_)
                | ThreadAction::SignIn
                | ThreadAction::OpenSettings { .. }
                | ThreadAction::ChooseFreeModels(_)
                | ThreadAction::Unqueue(_)
                | ThreadAction::EndWait(_)
                | ThreadAction::CancelMakeProject
                | ThreadAction::ToggleShareMenu
                | ThreadAction::PickClipboardShare(_)
                | ThreadAction::ClearClipboardShare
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
                | ThreadAction::RegenerateTitle(_)
                | ThreadAction::MarkUnread(_)
                | ThreadAction::Copy { .. }
        );
        if (self.state.sending || self.state.loading) && !allowed_while_busy {
            return false;
        }
        match action {
            ThreadAction::List => {
                self.take_pending_question(true);
                self.collapsed_ask_id = None;
                self.sync_composer_placeholder(effects);
                self.state.list_view = true;
                self.kept_unread = None;
                self.confirm_delete = false;
                self.delete_target = None;
                self.shares.share_menu = None;
                self.shares.visual_picker_target = None;
                self.project.close();
                effects.push(AgentEffect::ResetScroll);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::New | ThreadAction::Open(_) => {
                if !self.state.connected {
                    return false;
                }
                self.take_pending_question(true);
                self.collapsed_ask_id = None;
                self.kept_unread = None;
                self.confirm_delete = false;
                self.delete_target = None;
                self.shares.share_menu = None;
                self.shares.visual_picker_target = None;
                self.project.close();
                let thread = match action {
                    ThreadAction::Open(t) => Some(t),
                    _ => {
                        self.shares.new_thread_clipboard = ClipboardShareMode::Off;
                        self.shares.new_thread_visual = VisualShareMode::Off;
                        self.shares.new_thread_use = VisualShareMode::Off;
                        None
                    }
                };
                if self.state.select_thread(thread.clone()) {
                    // Clear `opened` until Lever delivers the selected thread so seen-marking waits for display.
                    self.opened = None;
                    if self.state.configured {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Select { thread }));
                    }
                }
                let draft = self.drafts.get(&draft_key(&self.state)).cloned().unwrap_or_default();
                self.set_composer_text(draft, effects);
                self.sync_pending_question(effects);
                self.expanded_acts.clear();
                self.whole_acts.clear();
                self.expanded_context.clear();
                self.opened_turns.clear();
                self.expanded_subagents.clear();
                self.asked_commands = None;
                self.provider = None;
                self.effort_after = None;
                effects.push(AgentEffect::ResetScroll);
                effects.push(AgentEffect::ScrollToBottom);
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::AskMakeProject => {
                let can_open = self.state.thread.is_some() && self.state.connected && !self.state.mode_locked();
                if !can_open {
                    return false;
                }
                self.confirm_delete = false;
                self.project.close();
                self.project.making = true;
                self.project.place = Some("~/Projects".into());
                self.project.name.clear();
                self.project.folder = "~/Projects".into();
                self.state.error = None;
                effects.push(AgentEffect::SetProjectNameText(String::new()));
                effects.push(AgentEffect::SetProjectFolderText("~/Projects".into()));
                effects.push(AgentEffect::ProjectFormOpened);
                effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
            }
            ThreadAction::CancelMakeProject => {
                self.project.close();
                self.state.error = None;
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::PickProjectPlace(place) => {
                let next = join_project_place(&place, &self.project.name);
                self.project.place = Some(place);
                self.project.browse_open = false;
                self.project.browse_loading = false;
                self.project.error = None;
                self.state.error = None;
                self.project.folder = next.clone();
                effects.push(AgentEffect::SetProjectFolderText(next));
                if self.project.name.trim().is_empty() {
                    effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
                } else {
                    effects.push(AgentEffect::Focus(FocusTarget::ProjectFolder));
                }
            }
            ThreadAction::ToggleProjectBrowse => {
                if self.project.browse_open {
                    self.project.browse_open = false;
                    self.project.browse_loading = false;
                } else if self.state.configured {
                    self.project.error = None;
                    self.project.browse_open = true;
                    self.project.browse_loading = true;
                    let start = browse_start_path(&self.project.folder);
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs { path: start }));
                } else {
                    self.project.error = Some("The Agent is not reachable right now.".into());
                }
            }
            ThreadAction::BrowseProjectDir(dir) => {
                if self.state.configured {
                    self.project.error = None;
                    self.project.browse_open = true;
                    self.project.browse_loading = true;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::ListDirs {
                        path: Some(dir),
                    }));
                }
            }
            ThreadAction::UseProjectFolder(folder) => {
                self.project.place = None;
                self.project.browse_open = false;
                self.project.browse_loading = false;
                self.project.error = None;
                self.state.error = None;
                self.project.folder = folder.clone();
                effects.push(AgentEffect::SetProjectFolderText(folder));
                effects.push(AgentEffect::Focus(FocusTarget::ProjectFolder));
            }
            ThreadAction::ConfirmMakeProject => {
                let validated =
                    validate_project_form(&self.project.name, &self.project.folder, self.project.place.as_deref());
                let (req_name, req_place, req_path) = match validated {
                    Ok(triple) => triple,
                    Err(why) => {
                        self.project.error = Some(why);
                        effects.push(AgentEffect::SyncAgentView);
                        effects.push(AgentEffect::NotifyDrawer);
                        return true;
                    }
                };
                self.project.error = None;
                if self.state.connected
                    && !self.state.mode_locked()
                    && self.state.configured
                    && let Some(thread) = self.state.thread.clone()
                {
                    self.state.loading = true;
                    self.state.error = None;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::MakeProject {
                        thread,
                        name: req_name,
                        place: req_place,
                        path: req_path,
                    }));
                }
            }
            ThreadAction::AskDelete => {
                self.project.close();
                self.confirm_delete = true;
                self.delete_target = None;
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::AskDeleteThread(thread) => {
                self.project.close();
                self.shares.share_menu = None;
                self.confirm_delete = true;
                // Use `delete_target: None` when confirming the open thread to match `AskDelete`.
                self.delete_target = (self.state.thread.as_deref() != Some(thread.as_str())).then_some(thread);
                effects.push(AgentEffect::Focus(FocusTarget::Surface));
            }
            ThreadAction::CancelDelete => {
                self.confirm_delete = false;
                self.delete_target = None;
                effects.push(AgentEffect::Focus(
                    if self.state.list_view || self.state.thread.is_none() {
                        FocusTarget::Surface
                    } else {
                        FocusTarget::Composer
                    },
                ));
            }
            ThreadAction::Archive | ThreadAction::Delete => {
                let delete = matches!(action, ThreadAction::Delete);
                let target = self
                    .delete_target
                    .take()
                    .filter(|_| delete)
                    .or_else(|| self.state.thread.clone());
                if let Some(thread) = target {
                    self.end_thread(thread, delete, effects);
                }
                self.confirm_delete = false;
            }
            ThreadAction::ArchiveThread(thread) => self.end_thread(thread, false, effects),
            ThreadAction::Rename { thread, title } => {
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                let named = self
                    .state
                    .threads
                    .iter()
                    .find(|t| t.thread == thread)
                    .map(|t| t.title.as_str());
                if title.is_empty() {
                    self.state.error = Some("A thread's title cannot be empty.".into());
                } else if named != Some(title.as_str()) && self.state.configured {
                    self.state.error = None;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Rename { thread, title }));
                }
            }
            ThreadAction::RegenerateTitle(thread) => {
                if self.state.configured {
                    self.state.error = None;
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::RegenerateTitle { thread }));
                }
            }
            ThreadAction::MarkUnread(thread) => {
                if self.state.configured {
                    if self.state.thread.as_deref() == Some(thread.as_str()) {
                        self.kept_unread = Some(thread.clone());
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
                        .threads
                        .iter()
                        .find(|t| t.thread == thread)
                        .map(|t| t.cwd.clone())
                        .filter(|cwd| !cwd.is_empty());
                    match folder {
                        Some(folder) => effects.push(AgentEffect::Copy(folder)),
                        None => self.state.error = Some("This thread has no folder to copy.".into()),
                    }
                }
                CopyWhat::Thread => {
                    if self.state.configured {
                        self.state.error = None;
                        self.copying.insert(thread.clone());
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::Transcript { thread }));
                    }
                }
            },
            ThreadAction::Unqueue(id) => {
                if self.state.configured
                    && let Some(thread) = self.state.thread.clone()
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Unqueue {
                        thread,
                        queued: id,
                    }));
                }
            }
            ThreadAction::EndWait(wait) => {
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::EndWait { wait }));
                }
            }
            ThreadAction::Act(id) => {
                if !self.expanded_acts.remove(&id) {
                    self.expanded_acts.insert(id);
                }
            }
            ThreadAction::ActWhole(id) => {
                if !self.whole_acts.remove(&id) {
                    self.whole_acts.insert(id);
                }
            }
            ThreadAction::Context(turn) => {
                if !self.expanded_context.remove(&turn) {
                    self.expanded_context.insert(turn);
                }
            }
            ThreadAction::Acts(turn) => {
                if !self.opened_turns.remove(&turn) {
                    self.opened_turns.insert(turn);
                }
            }
            ThreadAction::Subagent(id) => {
                if !self.expanded_subagents.remove(&id) {
                    self.expanded_subagents.insert(id);
                }
            }
            ThreadAction::ChooseFreeModels(enabled) => {
                if self.state.connected && !self.state.no_harness && self.state.configured {
                    self.state.error = None;
                    if enabled {
                        self.state.sign_in_launched = false;
                    }
                    let instance = self.state.opencode_instance_id().map(str::to_string);
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetFreeModels {
                        instance,
                        enabled,
                    }));
                }
            }
            ThreadAction::SignIn => {
                if self.state.connected && !self.state.no_harness {
                    self.state.error = None;
                    self.state.sign_in_launched = true;
                    effects.push(AgentEffect::AgentKeyboard(false));
                    effects.push(AgentEffect::LaunchSignIn);
                }
            }
            ThreadAction::OpenSettings { page } => {
                self.state.error = None;
                effects.push(AgentEffect::AgentKeyboard(false));
                effects.push(AgentEffect::LaunchSettings { page });
            }
            ThreadAction::ToggleShareMenu => {
                if self.state.connected && !self.state.no_harness && !self.state.needs_model_choice() {
                    self.shares.share_menu = if self.shares.share_menu == Some(ShareMenuKind::Clipboard) {
                        None
                    } else {
                        Some(ShareMenuKind::Clipboard)
                    };
                    self.shares.visual_picker_target = None;
                    self.state.error = None;
                }
            }
            ThreadAction::PickClipboardShare(mode) => {
                self.shares.share_menu = None;
                self.state.error = None;
                match (self.state.thread.clone(), mode) {
                    (None, ClipboardShareMode::Off) => {
                        self.shares.new_thread_clipboard = ClipboardShareMode::Off;
                    }
                    (None, ClipboardShareMode::Once) => {
                        self.shares.new_thread_clipboard = ClipboardShareMode::Once;
                    }
                    (None, ClipboardShareMode::Allowance) => {
                        self.shares.new_thread_clipboard = ClipboardShareMode::Allowance;
                    }
                    (Some(tid), ClipboardShareMode::Off) => {
                        self.clear_clipboard_share_for_thread(tid, effects);
                    }
                    (Some(tid), ClipboardShareMode::Once) => {
                        self.shares.pending_once_clipboard.insert(tid);
                    }
                    (Some(tid), ClipboardShareMode::Allowance) => {
                        self.shares.pending_once_clipboard.remove(&tid);
                        self.shares
                            .add_allowance_holder(AllowanceKey::clipboard(tid.clone()), AllowanceHolder::Composer);
                        if !self.state.has_clipboard_allowance(&tid) {
                            self.shares.pending_clipboard_allowance.insert(tid.clone());
                        }
                        self.shares.clipboard_attach_on_next_send.insert(tid.clone());
                        effects.push(AgentEffect::GrantShare(ShareGrant {
                            thread: tid,
                            kind: ShareKind::Clipboard,
                            target: None,
                            scope: ShareScope::Allowance,
                            token: None,
                        }));
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::ClearClipboardShare => {
                self.shares.share_menu = None;
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        self.shares.new_thread_clipboard = ClipboardShareMode::Off;
                    }
                    Some(tid) => {
                        self.clear_clipboard_share_for_thread(tid, effects);
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::ToggleVisualShareMenu => {
                if self.state.connected && !self.state.no_harness && !self.state.needs_model_choice() {
                    if self.shares.share_menu == Some(ShareMenuKind::Visual) {
                        self.shares.share_menu = None;
                        self.shares.visual_picker_target = None;
                    } else {
                        self.shares.share_menu = Some(ShareMenuKind::Visual);
                        self.shares.visual_picker_target = self.effective_visual_picker_target();
                    }
                    self.state.error = None;
                }
            }
            ThreadAction::SelectVisualTarget(target) => match self.desktop.check_visual_target_capturable(&target) {
                Ok(()) => {
                    self.shares.visual_picker_target = Some(target);
                    self.state.error = None;
                }
                Err(msg) => {
                    self.state.error = Some(msg);
                }
            },
            ThreadAction::PickVisualShare { target, scope } => {
                self.shares.share_menu = None;
                self.shares.visual_picker_target = None;
                self.state.error = None;
                if let Err(msg) = self.desktop.check_visual_target_capturable(&target) {
                    self.state.error = Some(msg);
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                } else {
                    match (self.state.thread.clone(), scope) {
                        (None, ShareScope::Once) => {
                            self.shares.new_thread_visual = VisualShareMode::Once(target);
                        }
                        (None, ShareScope::Allowance) => {
                            self.shares.new_thread_visual = VisualShareMode::Allowance(target);
                        }
                        (Some(tid), ShareScope::Once) => {
                            self.revoke_visual_allowance_for_thread(&tid, None, effects);
                            self.shares.pending_once_visual.insert(tid, target);
                        }
                        (Some(tid), ShareScope::Allowance) => {
                            self.shares.pending_once_visual.remove(&tid);
                            self.revoke_visual_allowance_for_thread(&tid, Some(&target), effects);
                            let key = AllowanceKey::visual(tid.clone(), &target);
                            self.shares.add_allowance_holder(key, AllowanceHolder::Composer);
                            if !self.state.has_allowance(&tid, target.kind(), Some(target.target())) {
                                self.shares.pending_visual_allowance.insert(tid.clone(), target.clone());
                            }
                            self.shares
                                .visual_attach_on_next_send
                                .insert(tid.clone(), target.clone());
                            effects.push(AgentEffect::GrantShare(ShareGrant {
                                thread: tid,
                                kind: target.kind(),
                                target: Some(target.target().to_string()),
                                scope: ShareScope::Allowance,
                                token: None,
                            }));
                        }
                    }
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::ClearVisualShare => {
                self.shares.share_menu = None;
                self.shares.visual_picker_target = None;
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        self.shares.new_thread_visual = VisualShareMode::Off;
                    }
                    Some(tid) => {
                        self.shares.pending_once_visual.remove(&tid);
                        self.revoke_visual_allowance_for_thread(&tid, None, effects);
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::RevokeVisualAllowance(target) => {
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        if self.shares.new_thread_visual.target() == Some(&target) {
                            self.shares.new_thread_visual = VisualShareMode::Off;
                        }
                    }
                    Some(tid) => {
                        let key = AllowanceKey::visual(tid.clone(), &target);
                        self.shares.allowance_holders.remove(&key);
                        self.shares.orphaned_allowances.remove(&key);
                        if self.shares.pending_visual_allowance.get(&tid) == Some(&target) {
                            self.shares.pending_visual_allowance.remove(&tid);
                        }
                        if self.shares.visual_attach_on_next_send.get(&tid) == Some(&target) {
                            self.shares.visual_attach_on_next_send.remove(&tid);
                        }
                        effects.push(AgentEffect::RevokeShare {
                            thread: tid,
                            kind: Some(target.kind()),
                            target: Some(target.target().to_string()),
                            token: None,
                        });
                    }
                }
            }
            ThreadAction::ToggleUseShareMenu => {
                if self.state.connected && !self.state.no_harness && !self.state.needs_model_choice() {
                    if self.shares.share_menu == Some(ShareMenuKind::Use) {
                        self.shares.share_menu = None;
                        self.shares.visual_picker_target = None;
                    } else {
                        self.shares.share_menu = Some(ShareMenuKind::Use);
                        self.shares.visual_picker_target = self.effective_visual_picker_target();
                    }
                    self.state.error = None;
                }
            }
            ThreadAction::PickUseShare { target, scope } => {
                self.shares.share_menu = None;
                self.shares.visual_picker_target = None;
                self.state.error = None;
                if let Err(msg) = self.desktop.check_visual_target_capturable_for(&target, true) {
                    self.state.error = Some(msg);
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                } else {
                    match (self.state.thread.clone(), scope) {
                        (None, ShareScope::Once) => {
                            self.shares.new_thread_use = VisualShareMode::Once(target);
                        }
                        (None, ShareScope::Allowance) => {
                            self.shares.new_thread_use = VisualShareMode::Allowance(target);
                        }
                        (Some(tid), ShareScope::Once) => {
                            self.shares.pending_once_use.insert(tid, target);
                        }
                        (Some(tid), ShareScope::Allowance) => {
                            if self.shares.pending_once_use.get(&tid) == Some(&target) {
                                self.shares.pending_once_use.remove(&tid);
                            }
                            let key = AllowanceKey::use_target(tid.clone(), &target);
                            self.shares.add_allowance_holder(key, AllowanceHolder::Composer);
                            if !self.state.has_allowance(&tid, target.use_kind(), Some(target.target())) {
                                self.shares.pending_use_allowance.insert(tid.clone(), target.clone());
                            }
                            self.shares.use_attach_on_next_send.insert(tid.clone(), target.clone());
                            effects.push(AgentEffect::GrantShare(ShareGrant {
                                thread: tid,
                                kind: target.use_kind(),
                                target: Some(target.target().to_string()),
                                scope: ShareScope::Allowance,
                                token: None,
                            }));
                        }
                    }
                    effects.push(AgentEffect::Focus(FocusTarget::Composer));
                }
            }
            ThreadAction::ClearUseShare => {
                self.shares.share_menu = None;
                self.shares.visual_picker_target = None;
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        self.shares.new_thread_use = VisualShareMode::Off;
                    }
                    Some(tid) => {
                        self.shares.pending_once_use.remove(&tid);
                        self.revoke_use_shares_for_thread(&tid, effects);
                    }
                }
                effects.push(AgentEffect::Focus(FocusTarget::Composer));
            }
            ThreadAction::RevokeUseShare(target) => {
                self.state.error = None;
                match self.state.thread.clone() {
                    None => {
                        if self.shares.new_thread_use.target() == Some(&target) {
                            self.shares.new_thread_use = VisualShareMode::Off;
                        }
                    }
                    Some(tid) => {
                        let was_staged = if self.shares.pending_once_use.get(&tid) == Some(&target) {
                            self.shares.pending_once_use.remove(&tid);
                            true
                        } else {
                            false
                        };
                        let key = AllowanceKey::use_target(tid.clone(), &target);
                        let had_holder = self.shares.allowance_holders.remove(&key).is_some();
                        self.shares.orphaned_allowances.remove(&key);
                        let was_pending_allow = if self.shares.pending_use_allowance.get(&tid) == Some(&target) {
                            self.shares.pending_use_allowance.remove(&tid);
                            true
                        } else {
                            false
                        };
                        if self.shares.use_attach_on_next_send.get(&tid) == Some(&target) {
                            self.shares.use_attach_on_next_send.remove(&tid);
                        }
                        let is_live_in_fulcrum =
                            self.state.has_allowance(&tid, target.use_kind(), Some(target.target()))
                                || self
                                    .state
                                    .turn_uses(&tid)
                                    .iter()
                                    .any(|(k, t)| k == target.use_kind().as_str() && t == target.target());
                        if !was_staged || had_holder || was_pending_allow || is_live_in_fulcrum {
                            effects.push(AgentEffect::RevokeShare {
                                thread: tid,
                                kind: Some(target.use_kind()),
                                target: Some(target.target().to_string()),
                                token: None,
                            });
                        }
                    }
                }
            }
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
        true
    }
}
