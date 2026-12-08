//! Harness event dispatch: maps each normalized [`HarnessEvent`] into state
//! updates, SQLite writes, and outbound [`Effects`].

use super::turns::TurnDispatch;
use super::wire::{
    ACTIVITY, Broadcast, Effects, NEW_SESSION_NOTE, NEW_SESSION_SOURCE, NO_MODEL_MESSAGE, PeerReply, UNSAVED_MESSAGE,
    UNSAVED_SESSION_MESSAGE, act_event_json, commands_json, default_cwd, efforts_reply_json, error_json,
    models_reply_json, store_failed, subagent_act_event_json, unix_now,
};
use super::{HarnessKey, Service};
use crate::harness::{EffortOption, HarnessCommand, HarnessEvent, ModelCatalog, TurnOutcome};
use crate::log::{Event, Log};
use crate::store::{ActPatch, SubagentActPatch};
use serde_json::json;

impl Service {
    pub(super) fn apply_harness_event(&mut self, key: &HarnessKey, event: HarnessEvent, log: &mut Log) -> Effects {
        match event {
            HarnessEvent::SessionDeleted { thread_id, result } => self.finish_delete(&thread_id, result, None, log),
            HarnessEvent::SteerAnswered { steer, taken } => self.steer_answered(steer, taken, log),
            HarnessEvent::Initialized => self.on_initialized(key, log),
            HarnessEvent::InitializeFailed { message } => self.on_initialize_failed(key, &message, log),
            HarnessEvent::ModelsProbed(result) => self.on_models_probed(key, result, log),
            HarnessEvent::SessionReady {
                thread_id,
                session_id,
                afresh,
                catalog,
                current_model,
            } => self.on_session_ready(&thread_id, &session_id, afresh, catalog, current_model, log),
            HarnessEvent::SessionFailed {
                thread_id,
                turn,
                message,
                no_models,
            } => self.on_session_failed(&thread_id, turn, message, no_models, log),
            HarnessEvent::ModelSet {
                thread_id,
                turn,
                model,
                catalog,
            } => self.on_model_set(&thread_id, turn, &model, catalog, log),
            HarnessEvent::ModelSetFailed {
                thread_id,
                turn,
                message,
            } => self.on_model_set_failed(&thread_id, turn, &message, log),
            HarnessEvent::CatalogUpdated {
                thread_id,
                catalog,
                current_model,
                current_mode,
                effort_changed,
            } => self.on_catalog_updated(&thread_id, catalog, current_model, current_mode, effort_changed, log),
            HarnessEvent::ModeSet { thread_id, turn } => self.on_mode_set(&thread_id, turn, log),
            HarnessEvent::ModeSetFailed {
                thread_id,
                turn,
                message,
            } => self.on_mode_set_failed(&thread_id, turn, &message, log),
            HarnessEvent::EffortSet { thread_id, turn } => self.on_effort_set(&thread_id, turn, log),
            HarnessEvent::EffortSetFailed {
                thread_id,
                turn,
                message,
            } => self.on_effort_set_failed(&thread_id, turn, &message, log),
            HarnessEvent::EffortsProbed { model, result } => self.on_efforts_probed(key, model, result),
            HarnessEvent::Commands { thread_id, commands } => self.on_commands(key, thread_id, commands),
            HarnessEvent::PermissionRequested {
                thread_id,
                harness_subagent_id,
                subagent_title,
                handle,
                harness_call_id,
                kind,
                title,
                detail,
                path,
                answers,
                questions,
            } => {
                if harness_subagent_id.is_none() && !self.turns.deleting(&thread_id) {
                    self.mark_handoff_delivered(&thread_id, log);
                }
                self.record_request(
                    &thread_id,
                    harness_subagent_id.as_deref(),
                    subagent_title.as_deref(),
                    handle,
                    &harness_call_id,
                    kind.as_deref(),
                    &title,
                    detail.as_deref(),
                    path.as_deref(),
                    &answers,
                    &questions,
                    log,
                )
            }
            HarnessEvent::PermissionWithdrawn { handle } => self.on_permission_withdrawn(key, handle, log),
            HarnessEvent::SubagentUpdated {
                thread_id,
                harness_subagent_id,
                title,
                state,
                error,
                from_launcher,
            } => self.handle_subagent_updated(
                &thread_id,
                &harness_subagent_id,
                title.as_deref(),
                state.as_deref(),
                error.as_deref(),
                from_launcher,
                log,
            ),
            HarnessEvent::SubagentMessage {
                thread_id,
                harness_subagent_id,
                title,
                role,
                text,
            } => self.on_subagent_message(&thread_id, &harness_subagent_id, title.as_deref(), &role, &text, log),
            HarnessEvent::SubagentAct {
                thread_id,
                harness_subagent_id,
                subagent_title,
                harness_call_id,
                kind,
                title,
                state,
                detail,
            } => self.on_subagent_act(
                &thread_id,
                &harness_subagent_id,
                subagent_title.as_deref(),
                &harness_call_id,
                kind.as_deref(),
                title.as_deref(),
                state.as_deref(),
                detail.as_deref(),
                log,
            ),
            HarnessEvent::TextChunk { thread_id, text } => self.on_text_chunk(&thread_id, &text, log),
            HarnessEvent::Act {
                thread_id,
                harness_call_id,
                is_new,
                kind,
                title,
                state,
                detail,
            } => self.on_act(
                &thread_id,
                &harness_call_id,
                is_new,
                kind.as_deref(),
                title.as_deref(),
                state.as_deref(),
                detail.as_deref(),
                log,
            ),
            HarnessEvent::TitleUpdated { thread_id, title } => self.on_title_updated(&thread_id, &title, log),
            HarnessEvent::UnknownUpdate {
                thread_id,
                raw_json,
                plain_text,
            } => {
                let after_turn = !self.turns.working_turns.contains_key(&thread_id);
                Effects {
                    broadcasts: self.record_note(&thread_id, &raw_json, &plain_text, after_turn, log),
                    replies: Vec::new(),
                }
            }
            HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome,
            } => self.on_prompt_finished(&thread_id, turn, outcome, log),
            HarnessEvent::HistoryLoaded {
                thread_id,
                history,
                catalog,
            } => self.finish_history_loaded(&thread_id, history, catalog, log),
            HarnessEvent::HistoryLoadFailed { thread_id, message } => self.fail_history_load(&thread_id, &message),
            HarnessEvent::SessionsListed(result) => self.on_sessions_listed(key, result, log),
            HarnessEvent::Exited => Effects::default(),
        }
    }

    fn on_initialized(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        if let Some(slot) = self.harnesses.get(key) {
            let inst_id = slot.instance_id.clone();
            let steering = slot.harness.capabilities().supports_steering;
            let who = slot.harness.signed_in_as().map(str::to_string);
            self.catalog.instance_mut(&inst_id).steering = steering;
            if who.is_some() {
                effects
                    .broadcasts
                    .extend(self.note_harness_signed_in_as(&inst_id, who.as_deref()));
            }
        }
        match key {
            HarnessKey::Thread(tid) => {
                let waiting = self
                    .turns
                    .working_turns
                    .get(tid)
                    .is_some_and(|t| matches!(t.dispatch, TurnDispatch::WaitingForInit));
                if waiting {
                    effects.broadcasts.extend(self.dispatch_turn(tid, log));
                }
                effects.extend(self.dispatch_history_load_for(tid));
                effects.extend(self.dispatch_deletes_for(key, log));
            }
            HarnessKey::Probe(inst_id) => {
                let inst_id = inst_id.clone();
                let pending_set_for_inst = self
                    .catalog
                    .pending_set_models
                    .iter()
                    .any(|p| !p.in_flight_on_session && p.instance_id == inst_id);
                let (needs_probe, effort_models) = {
                    let cat = self.catalog.instance_mut(&inst_id);
                    let needs =
                        std::mem::take(&mut cat.probe_wanted) || !cat.pending_models.is_empty() || pending_set_for_inst;
                    let models: Vec<String> = cat.pending_efforts.iter().map(|(_, m)| m.clone()).collect();
                    (needs, models)
                };
                if needs_probe && let Some(harness) = self.probe_harness_mut(&inst_id) {
                    harness.probe_models(&default_cwd());
                }
                if let Some(harness) = self.probe_harness_mut(&inst_id) {
                    for model in effort_models {
                        harness.probe_efforts(&default_cwd(), &model);
                    }
                }
                effects.extend(self.dispatch_deletes_for(key, log));
            }
            HarnessKey::Title(_) => {}
        }
        effects
    }

    fn on_initialize_failed(&mut self, key: &HarnessKey, message: &str, log: &mut Log) -> Effects {
        // What the harness said goes to the turns it fails, which are the
        // person's, and not into the log.
        let _ = log.write(Event::Error, "the harness could not be initialized");
        let mut effects = Effects::default();
        if let Some(tid) = key.thread_id()
            && let Some(turn) = self.turns.working_turns.get(tid).map(|t| t.turn)
        {
            effects.broadcasts.extend(self.fail_turn(tid, turn, message, log));
        }
        effects
            .replies
            .extend(self.fail_pending_peer_requests_for(key, message));
        effects.extend(self.kill_harness_slot(key, "it could not be initialized", log));
        effects
    }

    fn on_models_probed(&mut self, key: &HarnessKey, result: Result<ModelCatalog, String>, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        let Some(instance_id) = self.slot_instance_id(key) else {
            return effects;
        };
        if self.harnesses.get(key).is_some_and(|s| s.env_stale) || self.any_free_models_stale_for(&instance_id) {
            let msg = "Lever is restarting the harness after its settings changed; try again when active turns finish.";
            if let Some(cat) = self.catalog.by_instance.get_mut(&instance_id) {
                for (peer_id, _) in cat.pending_models.drain(..) {
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: error_json("working", msg),
                        subscribe: None,
                    });
                }
            }
            let mut remaining = Vec::new();
            for item in std::mem::take(&mut self.catalog.pending_set_models) {
                if item.in_flight_on_session || item.instance_id != instance_id {
                    remaining.push(item);
                } else if let Some(peer_id) = item.peer_id {
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: error_json("working", msg),
                        subscribe: None,
                    });
                }
            }
            self.catalog.pending_set_models = remaining;
            return effects;
        }
        match result {
            Ok(catalog) => {
                self.record_catalog_choice(&instance_id, &catalog, log);
                let free = self.free_hosted_models_for(&instance_id);
                let steering = self.catalog.instance(&instance_id).is_some_and(|c| c.steering);
                let waiters: Vec<(u64, bool)> = self
                    .catalog
                    .by_instance
                    .get_mut(&instance_id)
                    .map(|c| std::mem::take(&mut c.pending_models))
                    .unwrap_or_default();
                for (peer_id, include_hidden) in waiters {
                    let models = self.customized_models_for(&instance_id, &catalog, include_hidden);
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: models_reply_json(Some(&instance_id), &catalog, models, free, steering),
                        subscribe: None,
                    });
                }
                let mut remaining = Vec::new();
                let pending = std::mem::take(&mut self.catalog.pending_set_models);
                for item in pending {
                    if item.in_flight_on_session || item.instance_id != instance_id {
                        remaining.push(item);
                    } else {
                        let outcome = self.finish_set_model_with_catalog(
                            &instance_id,
                            &item.thread_id,
                            &item.model,
                            &catalog,
                            log,
                        );
                        effects.broadcasts.extend(outcome.broadcasts);
                        if let (Some(peer_id), Some(reply)) = (item.peer_id, outcome.reply) {
                            effects.replies.push(PeerReply {
                                peer_id,
                                message: reply,
                                subscribe: outcome.subscribe,
                            });
                        }
                    }
                }
                self.catalog.pending_set_models = remaining;
                self.catalog.instance_mut(&instance_id).commands_probed = true;
                self.apply_model_catalog(&instance_id, catalog, true, log, &mut effects);
            }
            Err(msg) => {
                if let Some(cat) = self.catalog.by_instance.get_mut(&instance_id) {
                    for (peer_id, _) in cat.pending_models.drain(..) {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: error_json("harness-error", &msg),
                            subscribe: None,
                        });
                    }
                }
                let mut remaining = Vec::new();
                for item in std::mem::take(&mut self.catalog.pending_set_models) {
                    if item.in_flight_on_session || item.instance_id != instance_id {
                        remaining.push(item);
                    } else if let Some(peer_id) = item.peer_id {
                        effects.replies.push(PeerReply {
                            peer_id,
                            message: error_json("harness-error", &msg),
                            subscribe: None,
                        });
                    }
                }
                self.catalog.pending_set_models = remaining;
            }
        }
        effects
    }

    fn on_session_ready(
        &mut self,
        thread_id: &str,
        session_id: &str,
        afresh: bool,
        catalog: Option<ModelCatalog>,
        current_model: Option<String>,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        let thread_key = HarnessKey::Thread(thread_id.to_string());
        self.sync_fallback_pid(&thread_key);
        let instance_id = self.slot_instance_id(&thread_key);
        if let Some(ref inst_id) = instance_id
            && let Some(slot) = self.harnesses.get(&thread_key)
        {
            let steering = slot.harness.capabilities().supports_steering;
            let who = slot.harness.signed_in_as().map(str::to_string);
            self.catalog.instance_mut(inst_id).steering = steering;
            if who.is_some() {
                effects
                    .broadcasts
                    .extend(self.note_harness_signed_in_as(inst_id, who.as_deref()));
            }
        }
        let slot_stale = self.harnesses.get(&thread_key).is_some_and(|s| s.env_stale);
        if let Some(cat) = catalog
            && !slot_stale
            && let Some(ref inst_id) = instance_id
        {
            self.apply_model_catalog(inst_id, cat, false, log, &mut effects);
        }
        // Across separate per-thread harness processes of the same instance,
        // ensure no two threads ever share or steal a live or loading session ID.
        let scope_instance = instance_id.as_deref().unwrap_or(crate::settings::OPENCODE_INSTANCE_ID);
        if self.session_owned_or_loading_elsewhere(scope_instance, thread_id, session_id) {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.forget_session(thread_id);
            }
            let waiting = self
                .turns
                .working_turns
                .get(thread_id)
                .filter(|active| matches!(active.dispatch, TurnDispatch::WaitingForSession))
                .map(|active| active.turn);
            if let Some(turn) = waiting {
                effects.broadcasts.extend(self.fail_turn(
                    thread_id,
                    turn,
                    "The harness gave this thread a session another thread is using.",
                    log,
                ));
            }
            return effects;
        }
        // The record must say the session is this thread's before Lever uses
        // it. Otherwise the record could still give its ID to the thread that
        // had it before, to load at a later start.
        if let Err(err) = self.store.set_harness_session_id(thread_id, session_id) {
            store_failed(log, &err);
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.forget_session(thread_id);
            }
            let waiting = self
                .turns
                .working_turns
                .get(thread_id)
                .filter(|active| matches!(active.dispatch, TurnDispatch::WaitingForSession))
                .map(|active| active.turn);
            if let Some(turn) = waiting {
                effects
                    .broadcasts
                    .extend(self.fail_turn(thread_id, turn, UNSAVED_SESSION_MESSAGE, log));
            }
            return effects;
        }
        if afresh {
            let after_turn = !self.turns.working_turns.contains_key(thread_id);
            effects.broadcasts.extend(self.record_note(
                thread_id,
                NEW_SESSION_SOURCE,
                NEW_SESSION_NOTE,
                after_turn,
                log,
            ));
        }
        // The session is the thread's. The turn that waits for it is the one
        // working now: the turn that first asked may have been stopped since.
        let desired_model = self
            .turns
            .working_turns
            .get(thread_id)
            .filter(|active| matches!(active.dispatch, TurnDispatch::WaitingForSession))
            .and_then(|active| active.desired_model.clone());
        let waiting_turn = self
            .turns
            .working_turns
            .get(thread_id)
            .filter(|active| matches!(active.dispatch, TurnDispatch::WaitingForSession))
            .map(|active| active.turn);
        if let Some(turn) = waiting_turn
            && self.thread_harness(thread_id).is_some()
        {
            if let Some(model) = desired_model
                && current_model.as_deref() != Some(model.as_str())
            {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.set_session_model(thread_id, Some(turn), session_id, &model);
                }
                if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                    active.dispatch = TurnDispatch::WaitingForModel;
                }
            } else {
                if let Some(ref model) = current_model {
                    if let Some(ref inst_id) = instance_id {
                        self.note_provider_models_seen(inst_id, true, log);
                    }
                    let changes = self.model_changes(thread_id, model);
                    match self.store.set_thread_model(thread_id, model, unix_now()) {
                        Ok(()) => effects.broadcasts.extend(changes),
                        Err(err) => store_failed(log, &err),
                    }
                }
                effects.broadcasts.extend(self.mirror_effort(thread_id, log));
                effects.broadcasts.extend(self.continue_turn(thread_id, log));
            }
        }
        effects
    }

    fn on_session_failed(
        &mut self,
        thread_id: &str,
        turn: u64,
        message: String,
        no_models: bool,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        let display = if no_models {
            let empty = ModelCatalog {
                supported: true,
                models: Vec::new(),
                default_model: None,
                modes: Vec::new(),
            };
            if let Some(inst_id) = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string())) {
                self.apply_model_catalog(&inst_id, empty, true, log, &mut effects);
            }
            NO_MODEL_MESSAGE.to_string()
        } else {
            message
        };
        effects
            .broadcasts
            .extend(self.fail_turn(thread_id, turn, &display, log));
        effects
    }

    fn on_model_set(
        &mut self,
        thread_id: &str,
        turn: Option<u64>,
        model: &str,
        catalog: Option<ModelCatalog>,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        let instance_id = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string()));
        if let Some(cat) = catalog
            && let Some(ref inst_id) = instance_id
        {
            self.apply_model_catalog(inst_id, cat, false, log, &mut effects);
        }
        if let Some(t) = turn {
            let still_waiting = self
                .turns
                .working_turns
                .get(thread_id)
                .is_some_and(|active| active.turn == t && matches!(active.dispatch, TurnDispatch::WaitingForModel));
            if !still_waiting {
                if let Some(pos) = self
                    .catalog
                    .pending_set_models
                    .iter()
                    .position(|p| p.in_flight_on_session && p.peer_id.is_none() && p.thread_id == thread_id)
                {
                    self.catalog.pending_set_models.remove(pos);
                }
                return effects;
            }
        }
        let changes = self.model_changes(thread_id, model);
        if let Err(err) = self.store.set_thread_model(thread_id, model, unix_now()) {
            store_failed(log, &err);
            if let Some(t) = turn {
                effects
                    .broadcasts
                    .extend(self.fail_turn(thread_id, t, UNSAVED_MESSAGE, log));
            } else if let Some(pos) = self
                .catalog
                .pending_set_models
                .iter()
                .position(|p| p.in_flight_on_session && p.thread_id == thread_id)
            {
                let item = self.catalog.pending_set_models.remove(pos);
                if let Some(peer_id) = item.peer_id {
                    effects.replies.push(PeerReply {
                        peer_id,
                        message: error_json("storage-error", &err),
                        subscribe: None,
                    });
                }
            }
            return effects;
        }
        effects.broadcasts.extend(changes);
        self.catalog.pending_effort_threads.remove(thread_id);
        if let Some(t) = turn {
            if self
                .turns
                .working_turns
                .get(thread_id)
                .is_some_and(|active| active.turn == t && matches!(active.dispatch, TurnDispatch::WaitingForModel))
            {
                effects.broadcasts.extend(self.mirror_effort(thread_id, log));
                effects.broadcasts.extend(self.continue_turn(thread_id, log));
            }
        } else if let Some(pos) = self
            .catalog
            .pending_set_models
            .iter()
            .position(|p| p.in_flight_on_session && p.thread_id == thread_id)
        {
            let item = self.catalog.pending_set_models.remove(pos);
            self.update_last_pick(Some(&item.instance_id), Some(model), Some(None), log);
            effects.broadcasts.extend(self.mirror_effort(thread_id, log));
            if let Some(peer_id) = item.peer_id {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: json!({
                        "reply": "model-set",
                        "thread": thread_id,
                        "model": model,
                    }),
                    subscribe: None,
                });
            }
        }
        effects
    }

    fn on_model_set_failed(&mut self, thread_id: &str, turn: Option<u64>, message: &str, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        if let Some(t) = turn {
            if self
                .turns
                .working_turns
                .get(thread_id)
                .is_some_and(|active| active.turn == t)
            {
                effects.broadcasts.extend(self.fail_turn(thread_id, t, message, log));
            } else if let Some(pos) = self
                .catalog
                .pending_set_models
                .iter()
                .position(|p| p.in_flight_on_session && p.peer_id.is_none() && p.thread_id == thread_id)
            {
                self.catalog.pending_set_models.remove(pos);
            }
        } else if let Some(pos) = self
            .catalog
            .pending_set_models
            .iter()
            .position(|p| p.in_flight_on_session && p.thread_id == thread_id)
        {
            let item = self.catalog.pending_set_models.remove(pos);
            if let Some(peer_id) = item.peer_id {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: error_json("invalid-model", message),
                    subscribe: None,
                });
            }
        }
        effects
    }

    fn on_catalog_updated(
        &mut self,
        thread_id: &str,
        catalog: Option<ModelCatalog>,
        current_model: Option<String>,
        current_mode: Option<String>,
        effort_changed: bool,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        let thread_key = HarnessKey::Thread(thread_id.to_string());
        self.sync_fallback_pid(&thread_key);
        let instance_id = self.slot_instance_id(&thread_key);
        if let Some(ref inst_id) = instance_id
            && let Some(slot) = self.harnesses.get(&thread_key)
        {
            let steering = slot.harness.capabilities().supports_steering;
            let who = slot.harness.signed_in_as().map(str::to_string);
            self.catalog.instance_mut(inst_id).steering = steering;
            if who.is_some() {
                effects
                    .broadcasts
                    .extend(self.note_harness_signed_in_as(inst_id, who.as_deref()));
            }
        }
        let slot_stale = self.harnesses.get(&thread_key).is_some_and(|s| s.env_stale);
        if !slot_stale
            && let Some(catalog) = catalog
            && let Some(ref inst_id) = instance_id
        {
            self.apply_model_catalog(inst_id, catalog, false, log, &mut effects);
        }
        if !slot_stale
            && let Some(ref inst_id) = instance_id
            && let Some(harness) = self.thread_harness(thread_id)
            && let Some(session_id) = harness.session_for_thread(thread_id)
            && let Some(model) = harness.session_current_model(session_id).map(str::to_string)
            && let Some(selector) = harness.session_effort(session_id).cloned()
        {
            self.catalog
                .instance_mut(inst_id)
                .efforts
                .insert(model, selector.options);
        }
        // What the harness says the session is at is the thread's, once Lever
        // has set the session to what the thread asks. A `set-effort` saved
        // while idle stays pending until the next turn applies it, unless the
        // session switched Models.
        if !self.settling(thread_id) {
            let mut model_changed = false;
            if let Some(model) = current_model {
                let changes = self.model_changes(thread_id, &model);
                model_changed = changes.is_some();
                match self.store.set_thread_model(thread_id, &model, unix_now()) {
                    Ok(()) => effects.broadcasts.extend(changes),
                    Err(err) => store_failed(log, &err),
                }
            }
            if model_changed {
                self.catalog.pending_effort_threads.remove(thread_id);
                effects.broadcasts.extend(self.mirror_effort(thread_id, log));
            } else if effort_changed && !self.catalog.pending_effort_threads.contains(thread_id) {
                effects.broadcasts.extend(self.mirror_effort(thread_id, log));
            }
        }
        // The harness changed the session's mode itself: the thread is in that
        // mode now. A turn that has yet to send its prompt sets its own mode on
        // the session still, and keeps it.
        if let Some(mode) = current_mode {
            let prompt_sent = self.turns.working_turns.get(thread_id).is_none_or(|a| {
                matches!(
                    a.dispatch,
                    TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
                )
            });
            // While a mode Lever asked for settles, what the harness says the
            // mode is goes by: how the change ends says what the thread's is.
            let settling_mode = self.catalog.has_mode_in_flight(thread_id);
            if prompt_sent && !settling_mode {
                if let Some(active) = self.turns.working_turns.get_mut(thread_id) {
                    active.mode = mode.clone();
                }
                if let Err(err) = self.store.set_thread_mode(thread_id, &mode, unix_now()) {
                    self.could_not_save(thread_id, &err, log);
                }
                effects.broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({ "event": "thread-updated", "thread": thread_id, "mode": mode }),
                });
            }
        }
        effects
    }

    fn on_mode_set(&mut self, thread_id: &str, turn: Option<u64>, log: &mut Log) -> Effects {
        if turn.is_some()
            && self
                .turns
                .working_turns
                .get(thread_id)
                .is_some_and(|a| Some(a.turn) == turn && matches!(a.dispatch, TurnDispatch::WaitingForMode))
        {
            return Effects {
                broadcasts: self.continue_turn(thread_id, log),
                replies: Vec::new(),
            };
        }
        self.catalog.modes_in_flight.retain(|(t, _)| t != thread_id);
        if turn.is_none() {
            return self.finish_set_mode(thread_id, None, log);
        }
        Effects::default()
    }

    fn on_mode_set_failed(&mut self, thread_id: &str, turn: Option<u64>, message: &str, log: &mut Log) -> Effects {
        self.catalog.modes_in_flight.retain(|(t, _)| t != thread_id);
        match turn {
            Some(turn) => Effects {
                broadcasts: self.fail_turn(thread_id, turn, message, log),
                replies: Vec::new(),
            },
            None => self.finish_set_mode(thread_id, Some(message), log),
        }
    }

    fn on_effort_set(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Effects {
        self.catalog.pending_effort_threads.remove(thread_id);
        if self
            .turns
            .working_turns
            .get(thread_id)
            .is_some_and(|a| a.turn == turn && matches!(a.dispatch, TurnDispatch::WaitingForEffort))
        {
            return Effects {
                broadcasts: self.continue_turn(thread_id, log),
                replies: Vec::new(),
            };
        } else {
            self.catalog.modes_in_flight.retain(|(t, _)| t != thread_id);
        }
        Effects::default()
    }

    fn on_effort_set_failed(&mut self, thread_id: &str, turn: u64, message: &str, log: &mut Log) -> Effects {
        self.catalog.pending_effort_threads.remove(thread_id);
        self.catalog.modes_in_flight.retain(|(t, _)| t != thread_id);
        let mut broadcasts = self.fail_turn(thread_id, turn, message, log);
        // The thread is at the effort the harness has it at, not the one it
        // refused, so the next turn does not ask for it again.
        broadcasts.extend(self.mirror_effort(thread_id, log));
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_efforts_probed(
        &mut self,
        key: &HarnessKey,
        model: String,
        result: Result<Vec<EffortOption>, String>,
    ) -> Effects {
        let mut effects = Effects::default();
        let Some(instance_id) = self.slot_instance_id(key) else {
            return effects;
        };
        let waiting: Vec<u64> = self
            .catalog
            .by_instance
            .get_mut(&instance_id)
            .map(|cat| {
                let w: Vec<u64> = cat
                    .pending_efforts
                    .iter()
                    .filter(|(_, wanted)| *wanted == model)
                    .map(|(peer_id, _)| *peer_id)
                    .collect();
                cat.pending_efforts.retain(|(_, wanted)| *wanted != model);
                w
            })
            .unwrap_or_default();
        if self.harnesses.get(key).is_some_and(|s| s.env_stale) || self.any_free_models_stale_for(&instance_id) {
            let msg = "Lever is restarting the harness after its settings changed; try again when active turns finish.";
            for peer_id in waiting {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: error_json("working", msg),
                    subscribe: None,
                });
            }
            return effects;
        }
        let message = match result {
            Ok(levels) => {
                let reply = efforts_reply_json(Some(&instance_id), &model, &levels);
                self.catalog.instance_mut(&instance_id).efforts.insert(model, levels);
                reply
            }
            Err(message) => error_json("harness-error", &message),
        };
        for peer_id in waiting {
            effects.replies.push(PeerReply {
                peer_id,
                message: message.clone(),
                subscribe: None,
            });
        }
        effects
    }

    fn on_commands(&mut self, key: &HarnessKey, thread_id: Option<String>, commands: Vec<HarnessCommand>) -> Effects {
        let mut effects = Effects::default();
        let instance_id = self.slot_instance_id(key);
        match thread_id {
            Some(thread_id) => {
                if self.catalog.thread_commands.get(&thread_id) != Some(&commands) {
                    let mut msg = json!({
                        "event": "commands",
                        "thread": thread_id,
                        "commands": commands_json(&commands),
                    });
                    if let Some(ref inst_id) = instance_id {
                        msg["instance"] = json!(inst_id);
                    }
                    effects.broadcasts.push(Broadcast {
                        thread_id: thread_id.clone(),
                        message: msg,
                    });
                    self.catalog.thread_commands.insert(thread_id, commands);
                }
            }
            None => {
                if let Some(inst_id) = instance_id {
                    let cat = self.catalog.instance_mut(&inst_id);
                    if cat.commands.as_ref() != Some(&commands) {
                        effects.broadcasts.push(Broadcast {
                            thread_id: ACTIVITY.to_string(),
                            message: json!({
                                "event": "commands",
                                "instance": inst_id,
                                "commands": commands_json(&commands),
                            }),
                        });
                        cat.commands = Some(commands);
                    }
                }
            }
        }
        effects
    }

    fn on_permission_withdrawn(&mut self, key: &HarnessKey, handle: u64, log: &mut Log) -> Effects {
        let Some(thread_id) = key.thread_id() else {
            return Effects::default();
        };
        let id = self
            .turns
            .waiting
            .iter()
            .find(|(_, w)| w.thread_id == thread_id && w.handle == handle)
            .map(|(id, _)| id.clone());
        let mut effects = Effects::default();
        if let Some(id) = id {
            effects.broadcasts = self.end_request(&id, "withdrawn", None, log);
        }
        effects
    }

    fn on_subagent_message(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        title: Option<&str>,
        role: &str,
        text: &str,
        log: &mut Log,
    ) -> Effects {
        let mut broadcasts = Vec::new();
        let Some((turn, sub)) = self.ensure_subagent(thread_id, harness_subagent_id, title, &mut broadcasts, log)
        else {
            return Effects::default();
        };
        // Flush any buffered tail from a prior role on this subagent before
        // appending the new role so message ordering stays exact.
        broadcasts.extend(self.flush_subagent_redactors(thread_id, turn, &sub.id, Some(role), log));
        let safe_text = self
            .turns
            .text_redactors
            .entry((thread_id.to_string(), format!("{}:{role}", sub.id)))
            .or_default()
            .push(text);
        if safe_text.is_empty() {
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        match self
            .store
            .append_subagent_message(thread_id, &sub.id, role, &safe_text, unix_now())
        {
            // Words that follow an act of the subagent's come with the
            // break the record put before them.
            Ok(Some(lead)) => {
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({
                        "event": "subagent-text",
                        "thread": thread_id,
                        "turn": turn,
                        "subagent": sub.id,
                        "role": role,
                        "text": format!("{lead}{safe_text}"),
                    }),
                });
            }
            Ok(None) => {}
            Err(err) => self.could_not_save(thread_id, &err, log),
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_subagent_act(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        subagent_title: Option<&str>,
        harness_call_id: &str,
        kind: Option<&str>,
        title: Option<&str>,
        state: Option<&str>,
        detail: Option<&str>,
        log: &mut Log,
    ) -> Effects {
        let mut broadcasts = Vec::new();
        let Some((turn, sub)) =
            self.ensure_subagent(thread_id, harness_subagent_id, subagent_title, &mut broadcasts, log)
        else {
            return Effects::default();
        };
        let call_key = (thread_id.to_string(), format!("{}:{harness_call_id}", sub.id));
        if title.is_some_and(crate::fulcrum::is_input_tool_title) {
            self.turns.suppressed_input_act_calls.insert(call_key);
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        if self.turns.suppressed_input_act_calls.contains(&call_key) {
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        let (safe_detail, is_share) = self.sanitize_share_act_detail(
            thread_id,
            &sub.id,
            turn,
            harness_call_id,
            false,
            kind,
            title,
            state,
            detail,
        );
        let patch = SubagentActPatch {
            subagent_id: &sub.id,
            thread_id,
            harness_call_id,
            kind,
            title,
            state,
            detail: safe_detail.as_deref(),
            replace_detail: is_share,
        };
        match self.store.upsert_subagent_act(&patch, unix_now()) {
            Ok(act) => {
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_act_event_json(thread_id, turn, &sub.id, &act),
                });
            }
            Err(err) => self.could_not_save(thread_id, &err, log),
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_text_chunk(&mut self, thread_id: &str, text: &str, log: &mut Log) -> Effects {
        let mut broadcasts = Vec::new();
        let Some(turn) = self.turn_for_session_update(thread_id, true, &mut broadcasts, log) else {
            return Effects::default();
        };
        self.mark_handoff_delivered(thread_id, log);
        let safe_text = self
            .turns
            .text_redactors
            .entry((thread_id.to_string(), String::new()))
            .or_default()
            .push(text);
        if safe_text.is_empty() {
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        // The answer still goes to who is watching. The turn's end says that
        // not all of it was saved. Words that follow an act come with the
        // break the record put before them.
        let lead = match self.store.append_answer(thread_id, turn, &safe_text, unix_now()) {
            Ok(lead) => lead,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                ""
            }
        };
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: json!({
                "event": "text",
                "thread": thread_id,
                "turn": turn,
                "text": format!("{lead}{safe_text}"),
            }),
        });
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_act(
        &mut self,
        thread_id: &str,
        harness_call_id: &str,
        is_new: bool,
        kind: Option<&str>,
        title: Option<&str>,
        state: Option<&str>,
        detail: Option<&str>,
        log: &mut Log,
    ) -> Effects {
        // A new act wakes a thread whose subagents ran; an update of an act
        // goes to the turn the act is in.
        let mut broadcasts = Vec::new();
        let Some(turn) = self.turn_for_session_update(thread_id, is_new, &mut broadcasts, log) else {
            return Effects::default();
        };
        self.mark_handoff_delivered(thread_id, log);
        let call_key = (thread_id.to_string(), harness_call_id.to_string());
        if title.is_some_and(crate::fulcrum::is_input_tool_title) {
            self.turns.suppressed_input_act_calls.insert(call_key);
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        if self.turns.suppressed_input_act_calls.contains(&call_key) {
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        let (safe_detail, is_share) =
            self.sanitize_share_act_detail(thread_id, "", turn, harness_call_id, is_new, kind, title, state, detail);
        let patch = ActPatch {
            thread_id,
            turn_number: turn,
            harness_call_id,
            is_new,
            kind,
            title,
            state,
            detail: safe_detail.as_deref(),
            replace_detail: is_share,
        };
        let (recorded_turn, act) = match self.store.upsert_act(&patch, unix_now()) {
            Ok(saved) => saved,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                return Effects {
                    broadcasts,
                    replies: Vec::new(),
                };
            }
        };
        self.turns
            .note_harness_act(thread_id, recorded_turn, &act.id, &act.state);
        broadcasts.push(Broadcast {
            thread_id: thread_id.to_string(),
            message: act_event_json(thread_id, recorded_turn, &act),
        });
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_title_updated(&mut self, thread_id: &str, title: &str, log: &mut Log) -> Effects {
        // A title the person or a Model wrote stands over the harness's own.
        match self
            .store
            .set_thread_title(thread_id, title, crate::store::TitleBy::Harness, unix_now())
        {
            Ok(true) => {}
            Ok(false) => return Effects::default(),
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                return Effects::default();
            }
        }
        Effects {
            broadcasts: vec![Broadcast {
                thread_id: thread_id.to_string(),
                message: json!({
                    "event": "thread-updated",
                    "thread": thread_id,
                    "title": title,
                }),
            }],
            replies: Vec::new(),
        }
    }

    fn on_prompt_finished(&mut self, thread_id: &str, turn: u64, outcome: TurnOutcome, log: &mut Log) -> Effects {
        // An answer for a turn that is not the one working ends nothing.
        if self
            .turns
            .working_turns
            .get(thread_id)
            .is_none_or(|active| active.turn != turn)
        {
            return Effects::default();
        }
        if matches!(outcome, TurnOutcome::Done) {
            self.mark_handoff_delivered(thread_id, log);
        }
        let unsaved = self
            .turns
            .working_turns
            .remove(thread_id)
            .is_some_and(|active| active.unsaved);
        let outcome = match outcome {
            TurnOutcome::Done if unsaved => TurnOutcome::Failed(UNSAVED_MESSAGE.to_string()),
            other => other,
        };
        let mut broadcasts = self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && w.turn == turn,
            "The turn ended before the share request was answered.",
        );
        self.cancel_terminal_reads(
            |r| r.thread_id == thread_id && r.turn == turn,
            "The turn ended before the terminal read finished.",
            true,
        );
        broadcasts.extend(self.cancel_waits(
            |tid, t, _| tid == thread_id && t == turn,
            "The turn ended before the wait finished.",
            true,
        ));
        self.captures
            .cancel_for_turn(thread_id, Some(turn), "The turn ended before the capture finished.");
        let cancelled_actions =
            self.pending_actions
                .cancel_for_turn(thread_id, Some(turn), "The turn ended before the action finished.");
        self.pending_peer_replies.extend(cancelled_actions);
        match outcome {
            TurnOutcome::Done => {
                broadcasts.extend(self.end_turn(thread_id, turn, "done", None, log));
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({
                        "event": "done",
                        "thread": thread_id,
                        "turn": turn,
                    }),
                });
                // A harness that gave its session no title by the end of
                // the thread's first turn has a Model write one.
                if turn == 1 {
                    broadcasts.extend(self.ask_for_first_title(
                        thread_id,
                        super::titles::FirstTitleAt::FirstTurnDone,
                        log,
                    ));
                }
            }
            TurnOutcome::Stopped => {
                // Cancellation may have happened before the harness ingested
                // the prompt into its session history; drop the cached ambient
                // snapshot and capture sessions so the next turn re-baselines cleanly.
                self.turns.forget_desktop_context(thread_id);
                self.drop_thread_capture_sessions(thread_id);
                broadcasts.extend(self.end_turn(thread_id, turn, "stopped", None, log));
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({
                        "event": "stopped",
                        "thread": thread_id,
                        "turn": turn,
                    }),
                });
            }
            TurnOutcome::Failed(msg) => {
                // If the turn failed, drop the cached ambient snapshot and
                // capture sessions for this thread so the next retry re-baselines.
                self.turns.forget_desktop_context(thread_id);
                self.drop_thread_capture_sessions(thread_id);
                broadcasts.extend(self.end_turn(thread_id, turn, "failed", Some(&msg), log));
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: json!({
                        "event": "failed",
                        "thread": thread_id,
                        "turn": turn,
                        "message": msg,
                    }),
                });
            }
        }
        Effects {
            broadcasts,
            replies: self.take_peer_replies(),
        }
    }
}
