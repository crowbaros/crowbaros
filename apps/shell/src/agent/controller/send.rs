// SPDX-License-Identifier: MIT
use super::super::state::{ModePick, SettingPick};
use super::super::types::{AgentCommand, QueuedState};
use super::*;
use crate::agent::slash::{self, Menu, Resolve, Run, Take};

impl AgentController {
    pub(super) fn refuse(&mut self, why: String, effects: &mut Vec<AgentEffect>) {
        self.composer.said_of = Some(self.composer.current_draft.clone());
        self.state.error = Some(why);
        effects.push(AgentEffect::SyncAgentView);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn take(&mut self, menu: &Menu, effects: &mut Vec<AgentEffect>) {
        let Some(item) = menu
            .items
            .get(self.slash_menu.highlight.min(menu.items.len().saturating_sub(1)))
        else {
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
                self.slash_menu.provider = None;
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
                    if !known && self.fetches.ask_efforts_once(model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            instance: Some(instance),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.slash_menu.effort_after = Some(model);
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
                self.slash_menu.provider = None;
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
                    if !known && self.fetches.ask_efforts_once(model.clone()) {
                        effects.push(AgentEffect::SendLeverCommand(AgentCommand::FetchEfforts {
                            instance: self.state.active_instance().map(str::to_string),
                            model: model.clone(),
                        }));
                    }
                }
                if typed {
                    self.slash_menu.effort_after = Some(model);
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
                self.fetches.picker_put_away();
                if typed || self.composer.current_draft.starts_with('/') {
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
        if self.state.needs_first_run_card()
            || self.state.list_view
            || self.in_hand.confirm_delete()
            || self.project_form_open()
        {
            return;
        }
        if let Some(pq) = &self.asks.pending_question {
            let req_id = pq.request_id.clone();
            self.question_advance(req_id, effects);
            return;
        }
        if let Some(menu) = self.menu()
            && !menu.items.is_empty()
        {
            return self.take(&menu, effects);
        }
        let resolved = slash::resolve(self.composer.current_draft.trim_end(), &self.state);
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
        let query = self.composer.current_draft.clone();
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
        let staged_visual_to_attach = self.shares.staged_visual_to_attach(&self.state, &self.desktop, &thread);
        if let Some(target) = staged_visual_to_attach.as_ref()
            && let Err(msg) = self.desktop.check_visual_target_capturable(target)
        {
            self.refuse(msg, effects);
            return;
        }
        let staged_use_to_attach = self.shares.staged_use_to_attach(&self.state, &self.desktop, &thread);
        if let Some(target) = staged_use_to_attach.as_ref()
            && let Err(msg) = self.desktop.check_visual_target_capturable_for(target, true)
        {
            self.refuse(msg, effects);
            return;
        }
        let has_queued_or_steering = self.state.turns.iter().any(|t| {
            t.queued
                .iter()
                .any(|q| matches!(q.state, QueuedState::Queued | QueuedState::Steering))
        });
        if let Some(tid) = thread.as_deref()
            && self.state.working()
            && (!self.state.steering || has_queued_or_steering)
            && self.shares.has_pending_once_use(tid)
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
        self.shares.close_share_menu();

        let (shares, grants_before_send, route_via_share_worker) =
            self.shares.take_for_send(&self.state, &self.desktop, &thread);

        self.composer.submitted = Some((key, query));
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
