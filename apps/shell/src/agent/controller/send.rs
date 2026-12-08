// SPDX-License-Identifier: MIT
use super::super::state::{ModePick, SettingPick};
use super::super::types::{AgentCommand, SendShare};
use super::*;
use crate::agent::slash::{self, Menu, Resolve, Run, Take};

impl AgentController {
    pub(super) fn refuse(&mut self, why: String, effects: &mut Vec<AgentEffect>) {
        self.said_of = Some(self.current_draft.clone());
        self.state.error = Some(why);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn take(&mut self, menu: &Menu, effects: &mut Vec<AgentEffect>) {
        let Some(item) = menu.items.get(self.highlight.min(menu.items.len().saturating_sub(1))) else {
            return;
        };
        match item.take.clone() {
            Take::Fill(text) => {
                self.state.error = None;
                self.set_composer_text(text, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Take::Run(run) => self.run(run, effects),
            Take::Refuse(why) => self.refuse(why, effects),
        }
    }

    pub(super) fn run(&mut self, run: Run, effects: &mut Vec<AgentEffect>) {
        self.run_with(run, true, effects);
    }

    /// Carries out a pick or a command. From the message box (`typed`) it
    /// takes what was typed out of the box, and offers a picked Model's
    /// effort levels next; from the picker it leaves the box as it is.
    pub(super) fn run_with(&mut self, run: Run, typed: bool, effects: &mut Vec<AgentEffect>) {
        match run {
            Run::PickInstanceModel { instance, model } => {
                let pick = self.state.pick_instance_model(&instance, &model);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                let known = self.state.efforts.contains_key(&model);
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                self.provider = None;
                if self.state.configured {
                    if let SettingPick::SetThread { thread, value } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetModel {
                            thread,
                            model: value,
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: Some(instance.clone()),
                            model: self.state.last_model.clone(),
                            effort: self.state.last_effort.clone(),
                        }));
                    }
                    if !known && self.asked_efforts.insert(model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            instance: Some(instance),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.effort_after = Some(model);
                }
            }
            Run::PickModel(model) => {
                let pick = self.state.pick_model(&model);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                let known = self.state.efforts.contains_key(&model);
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                self.provider = None;
                if self.state.configured {
                    if let SettingPick::SetThread { thread, value } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetModel {
                            thread,
                            model: value,
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: self
                                .state
                                .active_instance()
                                .map(str::to_string)
                                .or_else(|| self.state.offer_instance.clone()),
                            model: self.state.last_model.clone(),
                            effort: self.state.last_effort.clone(),
                        }));
                    }
                    if !known && self.asked_efforts.insert(model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            instance: self.state.active_instance().map(str::to_string),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.effort_after = Some(model);
                }
            }
            Run::PickEffort(effort) => {
                let pick = self.state.pick_effort(&effort);
                if pick == SettingPick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.state.configured {
                    if let SettingPick::SetThread { thread, value } = pick {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetEffort {
                            thread,
                            effort: Some(value),
                        }));
                    } else {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetLastPick {
                            instance: self
                                .state
                                .active_instance()
                                .map(str::to_string)
                                .or_else(|| self.state.offer_instance.clone()),
                            model: self.state.last_model.clone(),
                            effort: self.state.last_effort.clone(),
                        }));
                    }
                }
            }
            Run::PickMode(mode) => {
                let pick = self.state.pick_mode(&mode);
                if pick == ModePick::Refused {
                    return self.refuse(
                        "The Agent is working on this thread. /stop ends the turn.".into(),
                        effects,
                    );
                }
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.state.configured
                    && let ModePick::SetThread { thread, mode } = pick
                {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetMode { thread, mode }));
                }
            }
            Run::PickDefaultMode(mode) => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.state.configured {
                    effects.push(AgentEffect::SendLeverCommand(AgentCommand::SetDefaultMode { mode }));
                }
            }
            Run::SetFreeModels(enabled) => {
                if typed {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::ChooseFreeModels(enabled), effects) {
                    return;
                }
            }
            Run::SignIn => {
                if typed {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::SignIn, effects) {
                    return;
                }
            }
            Run::Settings => {
                self.picker_open = false;
                if typed || self.current_draft.starts_with('/') {
                    self.set_composer_text("", effects);
                }
                if self.apply_action(ThreadAction::OpenSettings { page: None }, effects) {
                    return;
                }
            }
            Run::New => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::New, effects) {
                    return;
                }
            }
            Run::Threads => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::List, effects) {
                    return;
                }
            }
            Run::MakeProject => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::AskMakeProject, effects) {
                    return;
                }
            }
            Run::Stop => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                self.stop_turn(effects);
            }
            Run::Archive => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::Archive, effects) {
                    return;
                }
            }
            Run::Delete => {
                if typed {
                    self.set_composer_text("", effects);
                }
                self.state.error = None;
                if self.apply_action(ThreadAction::AskDelete, effects) {
                    return;
                }
            }
        }
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn enter(&mut self, effects: &mut Vec<AgentEffect>) {
        if self.state.needs_first_run_card() || self.state.list_view || self.confirm_delete || self.project_form_open()
        {
            return;
        }
        if let Some(pq) = &self.pending_question {
            let req_id = pq.request_id.clone();
            self.question_advance(req_id, effects);
            return;
        }
        if let Some(menu) = self.menu()
            && !menu.items.is_empty()
        {
            return self.take(&menu, effects);
        }
        let resolved = slash::resolve(self.current_draft.trim_end(), &self.state);
        match resolved {
            Resolve::Send => self.send(effects),
            Resolve::Run(run) => self.run(run, effects),
            Resolve::Fill(text) => {
                self.set_composer_text(text, effects);
                self.reconcile_ui(effects);
                effects.push(AgentEffect::NotifyDrawer);
            }
            Resolve::Refuse(why) => self.refuse(why, effects),
        }
    }

    pub(super) fn send(&mut self, effects: &mut Vec<AgentEffect>) {
        let query = self.current_draft.clone();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return;
        }
        if self.state.needs_first_run_card() {
            return;
        }
        if self.state.no_models_available() {
            let harness = self.state.active_harness_name();
            self.state.missing_model = Some(format!(
                "No Model is available. Turn on {harness}'s free hosted Models or sign in to a provider."
            ));
            effects.push(AgentEffect::SyncAgentView);
            effects.push(AgentEffect::NotifyDrawer);
            return;
        }
        if !self.state.can_send() || !self.state.configured {
            return;
        }
        let thread = self.state.thread.clone();
        // Validate staged visual targets before consuming them so workspace switches preserve them for retry.
        let staged_visual_to_attach: Option<VisualShareTarget> = match thread.as_deref() {
            None => self
                .shares
                .new_thread_visual
                .target()
                .filter(|t| self.desktop.is_visual_target_live(t))
                .cloned(),
            Some(tid) => self
                .shares
                .pending_once_visual
                .get(tid)
                .filter(|t| self.desktop.is_visual_target_live(t))
                .cloned()
                .or_else(|| {
                    self.shares
                        .visual_attach_on_next_send
                        .get(tid)
                        .filter(|t| {
                            let pending_allow = self.shares.pending_visual_allowance.get(tid) == Some(*t);
                            let confirmed_allow = self.state.has_allowance(tid, t.kind(), Some(t.target()));
                            (confirmed_allow || pending_allow) && self.desktop.is_visual_target_live(t)
                        })
                        .cloned()
                }),
        };
        if let Some(target) = staged_visual_to_attach.as_ref()
            && let Err(msg) = self.desktop.check_visual_target_capturable(target)
        {
            self.refuse(msg, effects);
            return;
        }
        let staged_use_to_attach: Option<VisualShareTarget> = match thread.as_deref() {
            None => self
                .shares
                .new_thread_use
                .target()
                .filter(|t| self.desktop.is_visual_target_live(t))
                .cloned(),
            Some(tid) => self
                .shares
                .pending_once_use
                .get(tid)
                .filter(|t| self.desktop.is_visual_target_live(t))
                .cloned()
                .or_else(|| {
                    self.shares
                        .use_attach_on_next_send
                        .get(tid)
                        .filter(|t| {
                            let pending_allow = self.shares.pending_use_allowance.get(tid) == Some(*t);
                            let confirmed_allow = self.state.has_allowance(tid, t.use_kind(), Some(t.target()));
                            (confirmed_allow || pending_allow) && self.desktop.is_visual_target_live(t)
                        })
                        .cloned()
                }),
        };
        if let Some(target) = staged_use_to_attach.as_ref()
            && let Err(msg) = self.desktop.check_visual_target_capturable_for(target, true)
        {
            self.refuse(msg, effects);
            return;
        }
        let has_queued_or_steering = self.state.turns.iter().any(|t| {
            t.queued
                .iter()
                .any(|q| matches!(q.state.as_str(), "queued" | "steering"))
        });
        if let Some(tid) = thread.as_deref()
            && self.state.working()
            && (!self.state.steering || has_queued_or_steering)
            && self.shares.pending_once_use.contains_key(tid)
        {
            self.refuse(
                "Wait for the current turn to finish before sharing use for the next turn, or allow use for this thread."
                    .into(),
                effects,
            );
            return;
        }
        self.state.sending = true;
        self.state.error = None;
        let (mode, model, effort) = if thread.is_none() {
            (
                self.state.pending_mode.clone(),
                self.state.new_thread_model(),
                self.state.new_thread_effort(),
            )
        } else {
            (None, None, None)
        };
        let text = trimmed.to_string();
        let key = thread.clone().unwrap_or_default();
        self.shares.share_menu = None;
        self.shares.visual_picker_target = None;

        let mut shares = Vec::new();
        let mut grants_before_send: Vec<ShareGrant> = Vec::new();
        let mut route_via_share_worker = false;
        self.shares.unsent_attach = None;
        match thread.as_deref() {
            None => {
                let clip_mode = self.shares.new_thread_clipboard;
                let vis_mode = self.shares.new_thread_visual.clone();
                let use_mode = self.shares.new_thread_use.clone();
                let vis_active = match &vis_mode {
                    VisualShareMode::Off => None,
                    VisualShareMode::Once(t) if self.desktop.is_visual_target_live(t) => Some((t.clone(), false)),
                    VisualShareMode::Allowance(t) if self.desktop.is_visual_target_live(t) => Some((t.clone(), true)),
                    _ => None,
                };
                let use_active = match &use_mode {
                    VisualShareMode::Off => None,
                    VisualShareMode::Once(t) if self.desktop.is_visual_target_live(t) => Some((t.clone(), false)),
                    VisualShareMode::Allowance(t) if self.desktop.is_visual_target_live(t) => Some((t.clone(), true)),
                    _ => None,
                };
                self.shares.new_thread_clipboard = ClipboardShareMode::Off;
                self.shares.new_thread_visual = VisualShareMode::Off;
                self.shares.new_thread_use = VisualShareMode::Off;

                if clip_mode != ClipboardShareMode::Off || vis_active.is_some() || use_active.is_some() {
                    self.shares.pending_share_seq = self.shares.pending_share_seq.wrapping_add(1);
                    let pending_key = format!("pending:{:x}-{:x}", std::process::id(), self.shares.pending_share_seq);
                    let mut pending_grants = Vec::new();

                    if clip_mode != ClipboardShareMode::Off {
                        let is_allowance = clip_mode == ClipboardShareMode::Allowance;
                        let scope = if is_allowance {
                            ShareScope::Allowance
                        } else {
                            ShareScope::Once
                        };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:clip"));
                        pending_grants.push((ShareKind::Clipboard, None, is_allowance));
                        shares.push(SendShare {
                            kind: ShareKind::Clipboard.as_str().to_string(),
                            scope: scope.as_str().to_string(),
                            target: None,
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: ShareKind::Clipboard,
                            target: None,
                            scope,
                            token,
                        });
                    }
                    if let Some((target, is_allowance)) = vis_active {
                        let scope = if is_allowance {
                            ShareScope::Allowance
                        } else {
                            ShareScope::Once
                        };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:vis"));
                        pending_grants.push((target.kind(), Some(target.target().to_string()), is_allowance));
                        shares.push(SendShare {
                            kind: target.kind().as_str().to_string(),
                            scope: scope.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: target.kind(),
                            target: Some(target.target().to_string()),
                            scope,
                            token,
                        });
                    }
                    if let Some((target, is_allowance)) = use_active {
                        let scope = if is_allowance {
                            ShareScope::Allowance
                        } else {
                            ShareScope::Once
                        };
                        let token = (!is_allowance).then(|| format!("tok:{pending_key}:use"));
                        pending_grants.push((target.use_kind(), Some(target.target().to_string()), is_allowance));
                        shares.push(SendShare {
                            kind: target.use_kind().as_str().to_string(),
                            scope: scope.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: Some(pending_key.clone()),
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: pending_key.clone(),
                            kind: target.use_kind(),
                            target: Some(target.target().to_string()),
                            scope,
                            token,
                        });
                    }
                    self.shares.pending_new_thread_shares = Some(PendingNewThreadShares {
                        pending_key,
                        grants: pending_grants,
                    });
                    route_via_share_worker = true;
                }
            }
            Some(tid) => {
                self.shares.unsent_attach = Some(UnsentAttach {
                    thread: tid.to_string(),
                    clipboard: self.shares.clipboard_attach_on_next_send.contains(tid),
                    visual: self.shares.visual_attach_on_next_send.get(tid).cloned(),
                    use_target: self.shares.use_attach_on_next_send.get(tid).cloned(),
                });
                if self.shares.pending_once_clipboard.remove(tid) {
                    self.shares.pending_share_seq = self.shares.pending_share_seq.wrapping_add(1);
                    let token = Some(format!(
                        "tok:{:x}-{:x}:clip",
                        std::process::id(),
                        self.shares.pending_share_seq
                    ));
                    self.shares
                        .pending_once_sends
                        .push((AllowanceKey::clipboard(tid), token.clone()));
                    shares.push(SendShare {
                        kind: ShareKind::Clipboard.as_str().to_string(),
                        scope: ShareScope::Once.as_str().to_string(),
                        target: None,
                        share_thread: None,
                        token: token.clone(),
                    });
                    grants_before_send.push(ShareGrant {
                        thread: tid.to_string(),
                        kind: ShareKind::Clipboard,
                        target: None,
                        scope: ShareScope::Once,
                        token,
                    });
                    route_via_share_worker = true;
                } else {
                    let pending_allow = self.shares.pending_clipboard_allowance.contains(tid);
                    if (self.state.has_clipboard_allowance(tid) || pending_allow)
                        && self.shares.clipboard_attach_on_next_send.remove(tid)
                    {
                        shares.push(SendShare {
                            kind: ShareKind::Clipboard.as_str().to_string(),
                            scope: ShareScope::Allowance.as_str().to_string(),
                            target: None,
                            share_thread: None,
                            token: None,
                        });
                        // Serialize `Send` on the share worker so a pending `GrantShare` finishes in Fulcrum first.
                        route_via_share_worker |= pending_allow;
                    }
                }

                if let Some(target) = self.shares.pending_once_visual.remove(tid) {
                    if self.desktop.is_visual_target_live(&target) {
                        self.shares.pending_share_seq = self.shares.pending_share_seq.wrapping_add(1);
                        let token = Some(format!(
                            "tok:{:x}-{:x}:vis",
                            std::process::id(),
                            self.shares.pending_share_seq
                        ));
                        self.shares
                            .pending_once_sends
                            .push((AllowanceKey::visual(tid, &target), token.clone()));
                        shares.push(SendShare {
                            kind: target.kind().as_str().to_string(),
                            scope: ShareScope::Once.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: None,
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: tid.to_string(),
                            kind: target.kind(),
                            target: Some(target.target().to_string()),
                            scope: ShareScope::Once,
                            token,
                        });
                        route_via_share_worker = true;
                    }
                } else if let Some(attach_target) = self.shares.visual_attach_on_next_send.remove(tid) {
                    let pending_allow = self.shares.pending_visual_allowance.get(tid) == Some(&attach_target);
                    let confirmed_allow =
                        self.state
                            .has_allowance(tid, attach_target.kind(), Some(attach_target.target()));
                    if (confirmed_allow || pending_allow) && self.desktop.is_visual_target_live(&attach_target) {
                        shares.push(SendShare {
                            kind: attach_target.kind().as_str().to_string(),
                            scope: ShareScope::Allowance.as_str().to_string(),
                            target: Some(attach_target.target().to_string()),
                            share_thread: None,
                            token: None,
                        });
                        route_via_share_worker |= pending_allow;
                    }
                }

                if let Some(target) = self.shares.pending_once_use.remove(tid) {
                    if self.desktop.is_visual_target_live(&target) {
                        self.shares.pending_share_seq = self.shares.pending_share_seq.wrapping_add(1);
                        let token = Some(format!(
                            "tok:{:x}-{:x}:use",
                            std::process::id(),
                            self.shares.pending_share_seq
                        ));
                        self.shares
                            .pending_once_sends
                            .push((AllowanceKey::use_target(tid, &target), token.clone()));
                        shares.push(SendShare {
                            kind: target.use_kind().as_str().to_string(),
                            scope: ShareScope::Once.as_str().to_string(),
                            target: Some(target.target().to_string()),
                            share_thread: None,
                            token: token.clone(),
                        });
                        grants_before_send.push(ShareGrant {
                            thread: tid.to_string(),
                            kind: target.use_kind(),
                            target: Some(target.target().to_string()),
                            scope: ShareScope::Once,
                            token,
                        });
                        route_via_share_worker = true;
                    }
                } else if let Some(attach_target) = self.shares.use_attach_on_next_send.remove(tid) {
                    let pending_allow = self.shares.pending_use_allowance.get(tid) == Some(&attach_target);
                    let confirmed_allow =
                        self.state
                            .has_allowance(tid, attach_target.use_kind(), Some(attach_target.target()));
                    if (confirmed_allow || pending_allow) && self.desktop.is_visual_target_live(&attach_target) {
                        shares.push(SendShare {
                            kind: attach_target.use_kind().as_str().to_string(),
                            scope: ShareScope::Allowance.as_str().to_string(),
                            target: Some(attach_target.target().to_string()),
                            share_thread: None,
                            token: None,
                        });
                        route_via_share_worker |= pending_allow;
                    }
                }
            }
        }

        self.submitted = Some((key, query));
        self.reconcile_ui(effects);
        effects.push(AgentEffect::SyncAgentView);
        let instance = if thread.is_none() {
            self.state.active_instance().map(str::to_string)
        } else {
            None
        };
        let cmd = AgentCommand::Send {
            thread,
            instance,
            text,
            mode,
            model,
            effort,
            shares,
        };
        if self.state.hands_stopped {
            // Keep `hands_stopped` until Fulcrum confirms `stopped: false` so a failed resume retries on next send.
            self.stop_unconfirmed = false;
            effects.push(AgentEffect::ResumeAndSend {
                grants: grants_before_send,
                command: cmd,
            });
        } else if route_via_share_worker {
            effects.push(AgentEffect::SendWithShare {
                grants: grants_before_send,
                command: cmd,
            });
        } else {
            effects.push(AgentEffect::SendLeverCommand(cmd));
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn stop_turn(&self, effects: &mut Vec<AgentEffect>) {
        if self.state.configured
            && let Some(thread) = self.state.thread.clone()
        {
            effects.push(AgentEffect::SendLeverCommand(AgentCommand::Stop {
                thread,
                turn: self.state.current_turn(),
            }));
        }
    }
}
