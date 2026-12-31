//! Harness event dispatch: maps each normalized [`HarnessEvent`] into state
//! updates, SQLite writes, and outbound [`Effects`], and sends a thread's
//! harness what waited for it to start or for the one before it to end.

use super::catalog::{CatalogSource, ProbeAnswer};
use super::compaction::shows_usage;
use super::secrets::InputReply;
use super::slots::Held;
use super::turns::TurnDispatch;
use super::wire::{
    ACTIVITY, Broadcast, Effects, NEW_SESSION_NOTE, NEW_SESSION_SOURCE, PeerReply, SWITCH_OFF_SOURCE, ThreadChange,
    TurnEnd, UNSAVED_MESSAGE, UNSAVED_SESSION_MESSAGE, commands_wire, default_cwd, efforts_reply, error_reply,
    models_reply, store_failed, thread_moved, thread_updated, turn_ended,
};
use super::{HarnessKey, Service};
use crate::harness::{
    CompactionStatus, ContextUsage, EffortOption, EffortTarget, Failure, HarnessCommand, HarnessEvent, ModelCatalog,
    TurnOutcome,
};
use crate::log::{Event, Log};
use crate::service::harness_gone::ProcessEnd;
use crate::store::{ActPatch, HandoffKind, SubagentActPatch, ThreadMeta};
use crowbar_protocol::lever::{
    ActState, CompactionState, ErrorCode, Event as WireEvent, Reply as WireReply, RequestState, SubagentState,
    TurnState,
};

enum SubagentActSource<'a> {
    Session(Option<&'a str>),
    Recorded(u64, String),
}

impl Service {
    fn redact_failure(&self, key: &HarnessKey, event: &mut HarnessEvent) {
        let (thread, message) = match event {
            HarnessEvent::InitializeFailed { failure } => {
                let Some(thread) = key.thread_id() else { return };
                (thread, &mut failure.message)
            }
            HarnessEvent::SessionFailed { thread_id, failure, .. }
            | HarnessEvent::PromptFinished {
                thread_id,
                outcome: TurnOutcome::Failed(failure),
                ..
            }
            | HarnessEvent::OwnTurnFinished {
                thread_id,
                outcome: TurnOutcome::Failed(failure),
            } => (thread_id.as_str(), &mut failure.message),
            HarnessEvent::SessionDeleted {
                thread_id,
                result: Err(message),
            }
            | HarnessEvent::ModelSetFailed { thread_id, message, .. }
            | HarnessEvent::ModeSetFailed { thread_id, message, .. }
            | HarnessEvent::EffortSetFailed { thread_id, message, .. }
            | HarnessEvent::SwitchesSetFailed { thread_id, message, .. }
            | HarnessEvent::HistoryLoadFailed { thread_id, message }
            | HarnessEvent::SubagentUpdated {
                thread_id,
                error: Some(message),
                ..
            }
            | HarnessEvent::LauncherRefused {
                thread_id,
                detail: Some(message),
                ..
            } => (thread_id.as_str(), message),
            _ => return,
        };
        if let std::borrow::Cow::Owned(redacted) = self.turns.secrets().redact(thread, message) {
            *message = redacted;
        }
    }

    pub(super) fn apply_harness_event(&mut self, key: &HarnessKey, mut event: HarnessEvent, log: &mut Log) -> Effects {
        self.redact_failure(key, &mut event);
        if matches!(
            event,
            HarnessEvent::ModelsProbed { result: Ok(_), .. } | HarnessEvent::SessionReady { .. }
        ) && let Some(instance) = self.slot_instance_id(key)
        {
            self.recheck_sign_in(instance);
        }
        match event {
            HarnessEvent::PromptSuggestion { session_id, turn, text } => Effects {
                broadcasts: self
                    .update_suggestion(key, &session_id, turn, text)
                    .into_iter()
                    .collect(),
                replies: Vec::new(),
            },
            HarnessEvent::Compaction { session_id, id, status } => {
                self.on_compaction(key, &session_id, id, status, log)
            }
            HarnessEvent::Usage { session_id, usage } => {
                if let Some(thread) = key.thread_id()
                    && !usage.is_unknown()
                    && self.thread_harness(thread).and_then(|h| h.session_for_thread(thread)) == Some(&session_id)
                    && let Err(error) = self.record().record_usage(thread, &session_id, usage)
                {
                    store_failed(log, &error);
                }
                Effects::default()
            }
            HarnessEvent::ContextUsage { session_id, usage } => {
                if let Some(thread) = key.thread_id()
                    && usage.is_some_and(ContextUsage::below_limit)
                    && self.thread_harness(thread).and_then(|h| h.session_for_thread(thread)) == Some(&session_id)
                    && self
                        .harnesses
                        .instance_of(key)
                        .and_then(|id| self.instance_config(id))
                        .is_some_and(|inst| inst.kind.idle_compaction())
                    && self.limited_slot(thread).is_none()
                {
                    self.record().rearm_idle_compaction(thread, &session_id, log);
                }
                self.on_context(key, &session_id, usage)
            }
            HarnessEvent::PromptAccepted { thread_id, turn } => {
                self.record().private_prompt_accepted(&thread_id, turn, log);
                Effects::default()
            }
            HarnessEvent::TurnBound {
                thread_id,
                turn,
                reference,
            } => {
                if self.activity_can_confirm_prompt(&thread_id) {
                    self.record().private_prompt_accepted(&thread_id, turn, log);
                }
                if let Err(err) = self.record().bind_turn_reference(&thread_id, turn, &reference) {
                    store_failed(log, &err);
                    self.request_kill_for_thread(&thread_id, "could not save the turn reference");
                }
                Effects::default()
            }
            HarnessEvent::PlanningChanged {
                thread_id,
                session_id,
                on,
            } => {
                if key.thread_id() != Some(thread_id.as_str()) {
                    return Effects::default();
                }
                self.invalidate_child_isolation(&thread_id);
                if let Err(err) = self
                    .record()
                    .set_planning(&thread_id, on.then_some(session_id.as_str()))
                {
                    store_failed(log, &err);
                }
                Effects::default()
            }
            HarnessEvent::AccessChanged {
                thread_id,
                session_id,
                mode,
                configured,
                source,
            } => {
                let mut effects = Effects::default();
                if key.thread_id() != Some(thread_id.as_str())
                    || session_id.as_deref().is_some_and(|sid| {
                        self.thread_harness(&thread_id)
                            .and_then(|h| h.session_for_thread(&thread_id))
                            != Some(sid)
                    })
                {
                    return effects;
                }
                let opening = self
                    .turns
                    .working_turn(&thread_id)
                    .and_then(|active| active.move_commit.as_ref())
                    .is_some_and(|pending| !pending.committed);
                if !opening {
                    effects
                        .broadcasts
                        .extend(self.stop_images_on_mode_change(&thread_id, &mode, log));
                    effects
                        .broadcasts
                        .extend(self.stop_incompatible_delegates(&thread_id, &mode, log));
                }
                match self
                    .record()
                    .effective_access(&thread_id, session_id.as_deref(), &mode, &configured, source)
                {
                    Ok(Some(change)) => {
                        self.invalidate_child_isolation(&thread_id);
                        effects.broadcasts.push(thread_updated(&thread_id, change));
                    }
                    Ok(None) => {}
                    Err(err) => {
                        store_failed(log, &err);
                        self.request_kill_for_thread(&thread_id, "could not save the thread's access");
                    }
                }
                effects
            }
            HarnessEvent::AutoUnavailableBeforePrompt {
                thread_id,
                turn,
                catalog,
            } => {
                if key.thread_id() != Some(thread_id.as_str())
                    || !self.turns.working_prompt(&thread_id, turn).is_some_and(|active| {
                        active.stop_asked.is_none()
                            && matches!(
                                active.dispatch,
                                TurnDispatch::WaitingForSession
                                    | TurnDispatch::WaitingForPromptAccess { .. }
                                    | TurnDispatch::PromptInFlight { .. }
                            )
                    })
                {
                    return Effects::default();
                }
                self.forget_given_instructions(&thread_id, turn);
                let mut effects = self.on_catalog_updated(&thread_id, Some(catalog), None, None, false, log);
                effects.broadcasts.extend(self.choose_access(
                    &thread_id,
                    turn,
                    "Codex can’t use Auto with the current folder settings and policy.",
                    log,
                ));
                effects
            }
            HarnessEvent::PromptAccessReady {
                thread_id,
                session_id,
                turn,
            } => {
                if key.thread_id() == Some(thread_id.as_str())
                    && let Some(active) = self.turns.working_turn(&thread_id)
                    && active.turn == turn
                    && matches!(&active.dispatch, TurnDispatch::WaitingForPromptAccess { session_id: expected } if expected == &session_id)
                {
                    return Effects {
                        broadcasts: self.prompt_access_ready(&thread_id, session_id, log),
                        ..Effects::default()
                    };
                }
                Effects::default()
            }
            HarnessEvent::CheckForkDiscard { thread_id, session_id } => {
                self.resolve_fork_discard(key, &thread_id, &session_id);
                Effects::default()
            }
            HarnessEvent::SessionDeleted { thread_id, result } => self.finish_delete(&thread_id, result, log),
            HarnessEvent::SteerAnswered { steer, taken } => {
                if let Some(effects) = self.subagent_steer_answered(key, steer, Some(taken.is_ok()), log) {
                    return effects;
                }
                let reply = if taken.is_ok() {
                    InputReply::Taken
                } else {
                    InputReply::Refused
                };
                if self.secret_files().input_steer_answered(steer, reply) {
                    return Effects::default();
                }
                if let Some(notice) = self.turns.take_notice(steer) {
                    return self.notice_answered(&notice, taken.is_ok(), log);
                }
                self.steer_answered(steer, taken, std::time::Instant::now(), log)
            }
            HarnessEvent::SteerUnconfirmed { steer, taken } => {
                if let Some(effects) = self.subagent_steer_answered(key, steer, None, log) {
                    return effects;
                }
                if self.secret_files().input_steer_answered(steer, InputReply::Uncertain) {
                    return Effects::default();
                }
                if let Some(notice) = self.turns.take_notice(steer) {
                    return self.notice_answered(&notice, taken, log);
                }
                self.steer_answered(
                    steer,
                    taken
                        .then_some(())
                        .ok_or_else(|| "The harness did not take the message.".to_string()),
                    std::time::Instant::now(),
                    log,
                )
            }
            HarnessEvent::SteerUncertain { steer } => {
                if let Some(effects) = self.subagent_steer_answered(key, steer, None, log) {
                    return effects;
                }
                if self.secret_files().input_steer_answered(steer, InputReply::Uncertain) {
                    return Effects::default();
                }
                match self.turns.take_notice(steer) {
                    Some(notice) => self.notice_answered(&notice, false, log),
                    None => self.steer_uncertain(steer, log),
                }
            }
            HarnessEvent::AccountChecked {
                request,
                authenticated,
                signed_in_as,
            } => {
                let Some((id, _)) = self.harnesses.current_harness(key) else {
                    return Effects::default();
                };
                let id = id.to_owned();
                Effects {
                    broadcasts: self.note_harness_account(&id, request, authenticated, signed_in_as, log),
                    replies: Vec::new(),
                }
            }
            HarnessEvent::Initialized => self.on_initialized(key, log),
            HarnessEvent::InitializeFailed { failure } => self.on_initialize_failed(key, &failure, log),
            HarnessEvent::ModelsProbed { cwd, result } => {
                self.on_probe_answer(key, ProbeAnswer::Models(cwd, result), log)
            }
            HarnessEvent::SessionReady {
                thread_id,
                session_id,
                afresh,
                catalog,
                current_model,
            } => self.session_opened(thread_id, session_id, afresh, catalog, current_model, log),
            HarnessEvent::SessionFailed {
                thread_id,
                turn,
                failure,
                no_models,
            } => self.on_session_failed(&thread_id, turn, failure, no_models, log),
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
            HarnessEvent::EffortSet { thread_id, turn } | HarnessEvent::SwitchesSet { thread_id, turn } => {
                self.on_choice_set(&thread_id, turn, log)
            }
            HarnessEvent::EffortSetFailed {
                thread_id,
                turn,
                message,
            }
            | HarnessEvent::SwitchesSetFailed {
                thread_id,
                turn,
                message,
            } => self.on_choice_set_failed(&thread_id, turn, &message, log),
            HarnessEvent::SwitchesChanged { thread_id, typed, note } => {
                self.on_switches_changed(&thread_id, typed, note.as_deref(), log)
            }
            HarnessEvent::EffortsProbed { target, result } => {
                self.on_probe_answer(key, ProbeAnswer::Efforts(target, result), log)
            }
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
                let mut handoff_broadcasts = Vec::new();
                if harness_subagent_id.is_none() && !self.turns.deleting(&thread_id) {
                    handoff_broadcasts = self.prompt_activity(&thread_id, log);
                }
                let mut effects = self.record_request(
                    super::requests::RecordedRequest {
                        thread_id: &thread_id,
                        harness_subagent_id: harness_subagent_id.as_deref(),
                        subagent_title: subagent_title.as_deref(),
                        handle,
                        harness_call_id: &harness_call_id,
                        kind: kind.as_deref(),
                        title: &title,
                        detail: detail.as_deref(),
                        path: path.as_deref(),
                        answers: &answers,
                        questions: &questions,
                    },
                    log,
                );
                if !handoff_broadcasts.is_empty() {
                    handoff_broadcasts.extend(effects.broadcasts);
                    effects.broadcasts = handoff_broadcasts;
                }
                effects
            }
            HarnessEvent::PermissionWithdrawn { handle } => self.on_permission_withdrawn(key, handle, log),
            HarnessEvent::SubagentUpdated {
                thread_id,
                harness_subagent_id,
                title,
                state,
                error,
                launch,
            } => {
                let launch = match launch {
                    Some(mut launch) if launch.run.is_some() => {
                        let Some(owner) = launch.run.and_then(|run| self.turns.run_owner(&thread_id, run)) else {
                            return Effects::default();
                        };
                        launch.turn = owner.turn();
                        launch.pending = owner.pending();
                        Some(launch)
                    }
                    other => other,
                };

                self.handle_subagent_updated(
                    &thread_id,
                    &harness_subagent_id,
                    super::subagents::SubagentUpdate {
                        title: title.as_deref(),
                        state: state.map(SubagentState::from),
                        error: error.as_deref(),
                        launch,
                    },
                    log,
                )
            }
            HarnessEvent::Launch { thread_id, event } => {
                if key.thread_id() != Some(&thread_id) || self.recorded().being_deleted(&thread_id) {
                    return Effects::default();
                }
                let mut changes = Effects::default();
                for (pending, owner) in self.turns.launch_event(&thread_id, event) {
                    changes.extend(self.identify_launch(
                        &thread_id,
                        pending,
                        owner.pending(),
                        owner.turn(),
                        Default::default(),
                        log,
                    ));
                }
                changes
            }
            HarnessEvent::SubagentOwner {
                thread_id,
                pending,
                parent,
                turn,
                launchers,
            } => {
                if key.thread_id() != Some(&thread_id) || self.recorded().being_deleted(&thread_id) {
                    return Effects::default();
                }
                self.identify_launch(&thread_id, pending, parent, turn, launchers, log)
            }
            HarnessEvent::LaunchedPrompt {
                thread_id,
                run,
                harness_subagent_id,
                text,
            } => {
                if key.thread_id() != Some(&thread_id) || self.recorded().being_deleted(&thread_id) {
                    return Effects::default();
                }
                let Some((turn, id)) = self.turns.launched_subagent(&thread_id, &harness_subagent_id, run) else {
                    return Effects::default();
                };
                let mut broadcasts = self.record().flush_subagent_text(&thread_id, turn, &id, None, log);
                broadcasts.extend(
                    self.record()
                        .subagent_text(&thread_id, turn, &id, ("prompt", &text, true), log),
                );
                Effects {
                    broadcasts,
                    replies: Vec::new(),
                }
            }
            HarnessEvent::LauncherRefused {
                thread_id,
                call,
                run,
                parent,
                refused,
                harness_call_id,
                detail,
            } => {
                if key.thread_id() != Some(&thread_id) || self.recorded().being_deleted(&thread_id) {
                    return Effects::default();
                }
                let Some(source) = self.turns.call_owner(&thread_id, call) else {
                    return Effects::default();
                };
                let Some(turn) = source.turn() else {
                    return Effects::default();
                };
                if let Some((session, title)) = refused
                    && self
                        .recorded()
                        .working_subagent_of_session(&thread_id, &session)
                        .is_none()
                    && self
                        .recorded()
                        .subagent_turn(&thread_id, &session)
                        .ok()
                        .flatten()
                        .is_some_and(|prior| prior != turn)
                {
                    return self.handle_subagent_updated(
                        &thread_id,
                        &session,
                        super::subagents::SubagentUpdate {
                            title: title.as_deref(),
                            state: Some(SubagentState::Failed),
                            error: detail.as_deref(),
                            launch: Some(crate::harness::SubagentLaunch {
                                turn: Some(turn),
                                pending: source.pending(),
                                ..Default::default()
                            }),
                        },
                        log,
                    );
                }
                let fields = super::shares::ShareActFields {
                    kind: Some("other"),
                    title: Some("Subagent"),
                    state: Some(&ActState::Failed),
                    detail: detail.as_deref(),
                };
                if let Some(parent) = parent {
                    let Some((turn, id)) = self.recorded().launched_subagent(&thread_id, &parent, turn, run) else {
                        return Effects::default();
                    };
                    self.on_subagent_act(
                        &thread_id,
                        &parent,
                        SubagentActSource::Recorded(turn, id),
                        &harness_call_id,
                        fields,
                        log,
                    )
                } else {
                    let previous = (self.turns.working_turn_number(&thread_id) != Some(turn)).then_some(turn);
                    self.on_act(&thread_id, &harness_call_id, false, previous, fields, log)
                }
            }
            HarnessEvent::SubagentMessage {
                thread_id,
                harness_subagent_id,
                title,
                role,
                text,
                begins,
            } => self.on_subagent_message(
                &thread_id,
                &harness_subagent_id,
                title.as_deref(),
                (&role, &text, begins),
                log,
            ),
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
                SubagentActSource::Session(subagent_title.as_deref()),
                &harness_call_id,
                super::shares::ShareActFields {
                    kind: kind.as_deref(),
                    title: title.as_deref(),
                    state: state.map(ActState::from).as_ref(),
                    detail: detail.as_deref(),
                },
                log,
            ),
            HarnessEvent::TextChunk { thread_id, text } => self.on_text_chunk(&thread_id, &text, log),
            HarnessEvent::ThoughtChunk {
                thread_id,
                harness_thought_id,
                text,
            } => self.on_thought_chunk(&thread_id, harness_thought_id.as_deref(), &text, log),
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
                None,
                super::shares::ShareActFields {
                    kind: kind.as_deref(),
                    title: title.as_deref(),
                    state: state.map(ActState::from).as_ref(),
                    detail: detail.as_deref(),
                },
                log,
            ),
            HarnessEvent::CommandProcess {
                thread_id,
                harness_subagent_id,
                harness_call_id,
                pid,
            } => {
                if key.thread_id() == Some(&thread_id) {
                    self.on_command_process(&thread_id, harness_subagent_id.as_deref(), &harness_call_id, pid);
                }
                Effects::default()
            }
            HarnessEvent::ActOutput {
                thread_id,
                harness_call_id,
                text,
            } => self.on_act_output(&thread_id, &harness_call_id, &text, log),
            HarnessEvent::FilesEdited { thread_id, paths } => {
                let turn = self
                    .turns
                    .working_turn_number(&thread_id)
                    .or_else(|| Some(self.recorded().latest_turn(&thread_id).ok()??.0));
                Effects {
                    broadcasts: turn.map_or_else(Vec::new, |turn| {
                        self.record().files_edited(&thread_id, turn, &paths, log)
                    }),
                    replies: Vec::new(),
                }
            }
            HarnessEvent::ActImages {
                thread_id,
                harness_subagent_id,
                harness_call_id,
                images,
            } => {
                self.pictures_reported(thread_id, harness_subagent_id, harness_call_id, images);
                Effects::default()
            }
            HarnessEvent::TitleUpdated { thread_id, title } => self.on_title_updated(&thread_id, &title, log),
            HarnessEvent::UnknownUpdate {
                thread_id,
                raw_json,
                plain_text,
            } => {
                let after_turn = !self.turns.has_working_turn(&thread_id);
                Effects {
                    broadcasts: self.record_note(&thread_id, &raw_json, &plain_text, after_turn, log),
                    replies: Vec::new(),
                }
            }
            HarnessEvent::NoteOnce { thread_id, text } => {
                let after_turn = !self.turns.has_working_turn(&thread_id);
                let broadcasts = if self.record().has_note(&thread_id, &text) {
                    Vec::new()
                } else {
                    self.record_note(&thread_id, "{}", &text, after_turn, log)
                };
                Effects {
                    broadcasts,
                    replies: Vec::new(),
                }
            }
            HarnessEvent::PromptFinished {
                thread_id,
                turn,
                outcome,
            } => self.on_prompt_finished(&thread_id, turn, outcome, log),
            HarnessEvent::OwnTurnBegan {
                thread_id,
                message,
                source,
            } => {
                let mut effects = Effects::default();
                if key.thread_id() == Some(&thread_id) {
                    self.turn_for_session_message(&thread_id, true, &message, source, &mut effects.broadcasts, log);
                }
                effects
            }
            HarnessEvent::OwnTurnFinished { thread_id, outcome } => match self.turns.harness_turn(&thread_id) {
                Some(turn) => {
                    let stopped = self
                        .turns
                        .working_turn(&thread_id)
                        .is_some_and(|active| active.stop_asked.is_some());
                    let outcome = if stopped { TurnOutcome::Stopped } else { outcome };
                    self.on_prompt_finished(&thread_id, turn, outcome, log)
                }
                None => {
                    if key.thread_id() == Some(&thread_id) {
                        self.turns.unrecorded_report_ended(&thread_id);
                        self.forget_report_processes(&thread_id);
                    }
                    Effects::default()
                }
            },
            HarnessEvent::HistoryLoaded {
                thread_id,
                history,
                catalog,
            } => self.finish_history_loaded(&thread_id, history, catalog, log),
            HarnessEvent::HistoryLoadFailed { thread_id, message } => self.finish_history_failed(thread_id, &message),
            HarnessEvent::SessionsListed(result) => self.on_sessions_listed(key, result, log),
            HarnessEvent::Exited => Effects::default(),
        }
    }

    fn note_steering(&mut self, key: &HarnessKey) {
        if let Some((id, harness)) = self.harnesses.current_harness(key) {
            self.catalog.note_steering(id, harness.capabilities().supports_steering);
        }
    }

    fn on_initialized(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        self.note_steering(key);
        self.recheck_deferred_fork_discards();
        match key {
            HarnessKey::Thread(tid) => {
                effects.extend(self.dispatch_held_for_harness(tid, log));
                effects.extend(self.dispatch_deletes_for(key, log));
            }
            HarnessKey::Probe(inst_id) => {
                self.start_probes(inst_id);
                effects.extend(self.dispatch_deletes_for(key, log));
            }
            HarnessKey::Title(_) | HarnessKey::ImageGen(_) => {}
        }
        effects
    }

    /// Sends a thread's ready harness the turn and the history load that
    /// waited for it.
    fn dispatch_held_for_harness(&mut self, thread_id: &str, log: &mut Log) -> Effects {
        if self
            .thread_harness(thread_id)
            .is_none_or(|h| !h.is_initialized() || h.has_background_archive())
        {
            return Effects::default();
        }
        let mut effects = Effects::default();
        let waiting = self
            .turns
            .working_turn(thread_id)
            .is_some_and(|t| matches!(t.dispatch, TurnDispatch::WaitingForInit));
        if waiting {
            effects.broadcasts.extend(self.dispatch_turn(thread_id, log));
        }
        effects.extend(self.dispatch_history_load_for(thread_id));
        effects
    }

    pub(super) fn instructions_read(&mut self, read: super::action_worker::SessionRead, log: &mut Log) -> Effects {
        let waiting = self.turns.working_turn_mut(&read.thread).filter(|active| {
            active.turn == read.turn && matches!(active.instructions, super::turns::SessionStart::Reading)
        });
        let Some(active) = waiting else {
            return Effects::default();
        };
        active.instructions = read.read.into();
        self.dispatch_held_for_harness(&read.thread, log)
    }

    pub(super) fn release_held(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        for (tid, held) in self.take_released_holds() {
            let key = HarnessKey::Thread(tid.clone());
            let waited_for_group = matches!(held, Held::Start { drain: Some(_), .. });
            if let Held::Start {
                instance_id, config, ..
            }
            | Held::BackgroundArchive { instance_id, config } = held
            {
                if !self.slot_has_active_work(&key) {
                    self.cancel_thread_socket_request(&tid);
                    continue;
                }
                if let Err(err) = self.try_harness_start(key.clone(), &instance_id, config, waited_for_group, log) {
                    if let Some(turn) = self.turns.working_turn_number(&tid) {
                        effects.broadcasts.extend(self.fail_turn(&tid, turn, err.clone(), log));
                    }
                    effects
                        .replies
                        .extend(self.fail_pending_peer_requests_for(&key, &err.message));
                    continue;
                }
            }
            if self
                .thread_harness(&tid)
                .is_some_and(|h| h.is_initialized() && !h.has_background_archive())
            {
                effects.extend(self.dispatch_held_for_harness(&tid, log));
                effects.extend(self.dispatch_deletes_for(&key, log));
            }
        }
        effects
    }

    fn on_initialize_failed(&mut self, key: &HarnessKey, failure: &Failure, log: &mut Log) -> Effects {
        // Route the harness message only to the turns it fails, not the log.
        let _ = log.write(Event::Error, "the harness could not be initialized");
        let mut effects = Effects::default();
        if let Some(tid) = key.thread_id()
            && let Some(turn) = self.turns.working_turn_number(tid)
        {
            effects
                .broadcasts
                .extend(self.fail_turn(tid, turn, failure.clone(), log));
        }
        effects
            .replies
            .extend(self.fail_pending_peer_requests_for(key, &failure.message));
        effects.extend(self.kill_harness_slot(key, "it could not be initialized", log));
        effects
    }

    fn on_probe_answer(&mut self, key: &HarnessKey, answer: ProbeAnswer, log: &mut Log) -> Effects {
        let Some(instance) = self.slot_instance_id(key) else {
            return Effects::default();
        };
        let answer = self.check_probe_answer(&instance, answer);
        self.apply_probe_answer(key, answer, log)
    }

    pub(super) fn apply_probe_answer(
        &mut self,
        key: &HarnessKey,
        answer: Option<ProbeAnswer>,
        log: &mut Log,
    ) -> Effects {
        match answer {
            Some(ProbeAnswer::Models(dir, result)) => self.on_models_probed(key, &dir, result, log),
            Some(ProbeAnswer::Efforts(target, result)) => self.on_efforts_probed(key, target, result, log),
            None => Effects::default(),
        }
    }

    fn on_models_probed(
        &mut self,
        key: &HarnessKey,
        dir: &str,
        result: Result<ModelCatalog, String>,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        let Some(instance_id) = self.slot_instance_id(key) else {
            return effects;
        };
        let home = dir == default_cwd();
        if self.harnesses.is_env_stale(key) || self.any_free_models_stale_for(&instance_id) {
            let msg = "Lever is restarting the harness after its settings changed; try again when active turns finish.";
            self.catalog
                .refuse_models_waiters_in(&instance_id, dir, ErrorCode::Working, msg, &mut effects.replies);
            return effects;
        }
        match result {
            Ok(catalog) => {
                let waiters = self.catalog.take_models_waiters(&instance_id, dir);
                self.apply_model_catalog(
                    &instance_id,
                    CatalogSource::Probe(dir, waiters.folder),
                    catalog,
                    true,
                    log,
                    &mut effects,
                );
                let Some(catalog) = self.model_catalog(&instance_id, dir) else {
                    return effects;
                };
                let free = self.free_hosted_models_for(&instance_id);
                let steering = self.catalog.steering(&instance_id);
                for query in waiters.queries {
                    let models = self.customized_models_for(&instance_id, catalog, query.include_hidden);
                    effects.replies.push(PeerReply {
                        peer_id: query.peer_id,
                        message: models_reply(Some(&instance_id), catalog, models, free, steering, query.project_start),
                        subscribe: None,
                    });
                }
                if !waiters.changes.is_empty() {
                    let catalog = catalog.clone();
                    for item in waiters.changes {
                        let outcome = self.finish_set_model_with_catalog(
                            &instance_id,
                            &item.thread_id,
                            &item.model,
                            &catalog,
                            item.requested_instance,
                            log,
                        );
                        effects.push_outcome(Some(item.peer_id), outcome);
                    }
                }
                self.catalog.note_offer_read(&instance_id, home);
            }
            Err(msg) => {
                self.catalog.refuse_models_waiters_in(
                    &instance_id,
                    dir,
                    ErrorCode::HarnessError,
                    &msg,
                    &mut effects.replies,
                );
            }
        }
        effects
    }

    pub(super) fn on_session_ready(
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
        if let Some(context) = self.harnesses.context_mut(&thread_key) {
            context.bind(session_id);
        }
        self.sync_fallback_pid(&thread_key);
        let instance_id = self.slot_instance_id(&thread_key);
        self.note_steering(&thread_key);
        let slot_stale = self.harnesses.is_env_stale(&thread_key);
        let live_catalog_modes = catalog.as_ref().map(|c| c.modes.clone());
        let offered: Option<Vec<String>> = catalog
            .as_ref()
            .filter(|c| c.supported && !c.models.is_empty())
            .map(|c| c.models.iter().map(|m| m.id.clone()).collect());
        if let Some(cat) = catalog
            && !slot_stale
            && !self.recorded().holds_old_session(thread_id)
            && let Some(ref inst_id) = instance_id
        {
            self.apply_model_catalog(
                inst_id,
                CatalogSource::Session(thread_id),
                cat,
                false,
                log,
                &mut effects,
            );
        }
        let session_key = self.session_store_key(&thread_key).map(str::to_string);
        let scope_instance = instance_id.as_deref().unwrap_or(crate::settings::OPENCODE_INSTANCE_ID);
        let fresh_goals = afresh && self.recorded().has_open_goals(thread_id).unwrap_or(true);
        let protected = fresh_goals
            || self.limited_slot(thread_id).is_some()
            || self.recorded().is_fork(thread_id)
            || self
                .turns
                .working_turn(thread_id)
                .is_some_and(|active| active.task_context.is_some() || active.launch.is_some());
        if self.session_owned_or_loading_elsewhere(scope_instance, thread_id, session_id)
            || (protected && !self.task_session_available(scope_instance, thread_id, session_id))
        {
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.forget_session(thread_id);
            }
            let waiting = self.turns.turn_waiting_for_session(thread_id);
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

        if self.limited_slot(thread_id).is_some()
            && let Some(active) = self.turns.working_turn(thread_id)
            && !active.from_person
            && let Some(expected) = &active.existing_session_id
            && (afresh || expected != session_id)
        {
            effects.extend(self.on_session_failed(
                thread_id,
                active.turn,
                "The harness could not resume the selected child’s session.".into(),
                false,
                log,
            ));
            return effects;
        }

        if let Some(active) = self.turns.working_turn(thread_id)
            && !active.harness_command
            && !active.has_quotes
            && self.has_harness_command(Some(thread_id), scope_instance, &active.message)
            && let Some(active) = self.turns.working_turn_mut(thread_id)
        {
            active.harness_command = true;
            active.handoff_prompt = None;
            active.handoff_pending = false;
        }
        let recovery = self.turns.working_turn(thread_id).filter(|active| {
            afresh
                && active.move_commit.is_none()
                && self
                    .thread_harness(thread_id)
                    .is_some_and(|h| !h.allows_fresh_fallback())
        });
        let defer_history = recovery.is_some_and(|active| active.harness_command);
        if let Some(active) = recovery.filter(|active| !active.harness_command) {
            let handoff = self.render_handoff_for_turn(
                thread_id,
                active.turn,
                &active.cwd,
                "the selected harness",
                HandoffKind::Harness,
                None,
            );
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.handoff_pending |= handoff.is_some();
                active.handoff_prompt = handoff;
            }
        }
        let uncommitted_move = self
            .turns
            .working_turn(thread_id)
            .and_then(|active| active.move_commit.as_ref().filter(|mc| !mc.committed).cloned());
        if let Some(mut mc) = uncommitted_move {
            let (turn_number, active_mode, harness_command, active_cwd) = match self.turns.working_turn(thread_id) {
                Some(active) => (
                    active.turn,
                    active.mode.clone(),
                    active.harness_command,
                    active.cwd.clone(),
                ),
                None => return effects,
            };
            let mut needs_access = false;
            if let Some(ref modes) = live_catalog_modes {
                let (reconciled_mode, tightened) =
                    self.reconcile_mode_for_target(&active_mode, &mc.to_instance, Some(modes));
                if reconciled_mode == crowbar_protocol::lever::CHOOSE_ACCESS {
                    needs_access = true;
                } else if tightened && reconciled_mode != active_mode {
                    self.invalidate_child_isolation(thread_id);
                    self.record().session_mode(thread_id, &reconciled_mode, log);
                    mc.mode_changed_to = Some(reconciled_mode.clone());
                    effects.broadcasts.push(thread_updated(
                        thread_id,
                        ThreadChange {
                            mode: Some(reconciled_mode),
                            ..ThreadChange::default()
                        },
                    ));
                }
            }
            let shared_fallback = mc.shared_resume && (afresh || mc.old_session_id.as_deref() != Some(session_id));
            let continued_session = mc.shared_resume && !shared_fallback;
            let prior_handoff_kind = self
                .recorded()
                .meta(thread_id)
                .ok()
                .flatten()
                .and_then(|m| m.effective_handoff_kind());
            if shared_fallback {
                if mc.had_needs_history {
                    effects.broadcasts.extend(self.record_note(
                        thread_id,
                        NEW_SESSION_SOURCE,
                        "The new harness could not resume the previous session, and its history was not loaded into Lever.",
                        false,
                        log,
                    ));
                } else if !harness_command {
                    let kind = prior_handoff_kind.map_or(HandoffKind::Harness, |cur| cur.combine(HandoffKind::Harness));
                    let rendered = self.render_handoff_for_turn(
                        thread_id,
                        turn_number,
                        &active_cwd,
                        &mc.to_harness_name,
                        kind,
                        Some(&mc.from_harness_name),
                    );
                    if let Some(active) = self.turns.working_turn_mut(thread_id) {
                        active.handoff_pending |= rendered.is_some();
                        active.handoff_prompt = rendered;
                    }
                }
            } else if mc.retried_fresh && mc.had_needs_history {
                effects.broadcasts.extend(self.record_note(
                    thread_id,
                    NEW_SESSION_SOURCE,
                    "The new harness could not resume the previous session, and its history was not loaded into Lever.",
                    false,
                    log,
                ));
            }
            mc.to_model = mc.to_model.or_else(|| current_model.clone());
            mc.shared_resume = continued_session;
            mc.ready_session = Some(session_id.to_owned());
            let Some(active) = self.turns.working_turn_mut(thread_id) else {
                return effects;
            };
            active.move_commit = Some(mc);
            if active.task_context.is_none() && !needs_access && !crate::factory::is_auto(&active_mode) {
                match self.commit_ready_move(thread_id, session_id, log) {
                    Ok(events) => effects.broadcasts.extend(events),
                    Err(events) => {
                        effects.broadcasts.extend(events);
                        return effects;
                    }
                }
            }
            if needs_access {
                effects.broadcasts.extend(self.choose_access(
                    thread_id,
                    turn_number,
                    crowbar_protocol::lever::HARNESS_WITHOUT_AUTO,
                    log,
                ));
                return effects;
            }
        } else {
            let (peers, ck) = self.continuation_peers(scope_instance);
            if self.turns.turn_waiting_for_session(thread_id).is_none()
                && let Ok(Some(meta)) = self.recorded().meta(thread_id)
                && let Some(owner) = meta.session_instance.as_deref()
            {
                let same_owner = owner == scope_instance
                    || meta
                        .session_continuation_key
                        .as_deref()
                        .filter(|s| !s.is_empty())
                        .is_some_and(|saved_ck| !ck.is_empty() && saved_ck == ck);
                if !same_owner {
                    if let Some(harness) = self.thread_harness_mut(thread_id) {
                        harness.forget_session(thread_id);
                    }
                    return effects;
                }
            }
            let peer_refs: Vec<&str> = peers.iter().map(String::as_str).collect();
            let ck_opt = session_key
                .as_deref()
                .or_else(|| (!ck.is_empty()).then_some(ck.as_str()));
            let native_fork = self.limited_slot(thread_id).is_none()
                && self
                    .thread_harness(thread_id)
                    .is_some_and(|h| h.forked_session(session_id));
            if let Err(err) = self.record().harness_session_for_peers(
                thread_id,
                session_id,
                &peer_refs,
                ck_opt,
                native_fork,
                fresh_goals || defer_history,
            ) {
                store_failed(log, &err);
                self.dispute_session(thread_id, scope_instance, session_id);
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.forget_session(thread_id);
                }
                let waiting = self.turns.turn_waiting_for_session(thread_id);
                if let Some(turn) = waiting {
                    effects
                        .broadcasts
                        .extend(self.fail_turn(thread_id, turn, UNSAVED_SESSION_MESSAGE, log));
                }
                return effects;
            }
            self.settle_session(scope_instance, session_id);
            if native_fork {
                let guide = self.side_guide(thread_id);
                if let Some(active) = self.turns.working_turn_mut(thread_id) {
                    active.handoff_prompt = guide;
                    active.handoff_pending = false;
                }
                effects
                    .broadcasts
                    .push(thread_updated(thread_id, ThreadChange::default()));
            }
            if afresh {
                if fresh_goals
                    && let Some(active) = self.turns.working_turn_mut(thread_id)
                    && active.carries_persons_goals()
                    && active.task_context.is_none()
                    && !active.harness_command
                {
                    active.task_context = Some(super::turns::TaskContext::Handoff);
                    active.handoff_pending = true;
                    active.handoff_prompt = None;
                }
                let after_turn = !self.turns.has_working_turn(thread_id);
                effects.broadcasts.extend(self.record_note(
                    thread_id,
                    NEW_SESSION_SOURCE,
                    NEW_SESSION_NOTE,
                    after_turn,
                    log,
                ));
            }
        }
        if let Some(offered) = offered
            && let Some(active) = self.turns.working_turn(thread_id)
            && active.model_inherited
            && let Some(model) = active.desired_model.as_deref()
            && !offered.iter().any(|m| m == model)
            && !instance_id
                .as_deref()
                .and_then(|id| self.instance_config(id))
                .is_some_and(|inst| inst.models.added.iter().any(|m| m.id == model))
            && let Some(active) = self.turns.working_turn_mut(thread_id)
        {
            active.desired_model = None;
        }
        effects
            .broadcasts
            .extend(self.record_given_instructions(thread_id, session_id, afresh, log));
        // Re-read the waiting turn since the original turn may have been stopped while the session opened.
        let desired_model = self
            .turns
            .working_turn(thread_id)
            .filter(|active| matches!(active.dispatch, TurnDispatch::WaitingForSession))
            .and_then(|active| active.desired_model.clone());
        let waiting_turn = self.turns.turn_waiting_for_session(thread_id);
        if let Some(turn) = waiting_turn
            && self.turns.working_turn(thread_id).is_some_and(|active| {
                active.carries_persons_goals() && active.task_context == Some(super::turns::TaskContext::Handoff)
            })
            && self.missing_goal_mode(thread_id, session_id)
            && self.recorded().needs_task_handoff(thread_id).unwrap_or(true)
        {
            effects.broadcasts.extend(self.fail_turn(
                thread_id, turn,
                "This harness cannot confirm access to the assignments. Choose a harness that can confirm the same access.",
                log,
            ));
            return effects;
        }
        if let Some(turn) = waiting_turn
            && self.thread_harness(thread_id).is_some()
        {
            if let Some(model) = desired_model
                && current_model.as_deref() != Some(model.as_str())
            {
                if let Some(harness) = self.thread_harness_mut(thread_id) {
                    harness.set_session_model(thread_id, Some(turn), session_id, &model);
                }
                if let Some(active) = self.turns.working_turn_mut(thread_id) {
                    active.auto_verified = false;
                    active.dispatch = TurnDispatch::WaitingForModel;
                    active.model_before_switch.clone_from(&current_model);
                }
            } else {
                if let Some(ref model) = current_model {
                    if let Some(ref inst_id) = instance_id
                        && self.thread_models_dir(thread_id, inst_id) == default_cwd()
                    {
                        self.note_provider_models_seen(inst_id, true, log);
                    }
                    match self.save_model(thread_id, model, true) {
                        (changes, Ok(())) => effects.broadcasts.extend(changes),
                        (_, Err(err)) => store_failed(log, &err),
                    }
                }
                effects.broadcasts.extend(self.mirror_choices(thread_id, log));
                effects.broadcasts.extend(self.continue_turn(thread_id, log));
            }
        }
        effects
    }

    fn on_session_failed(
        &mut self,
        thread_id: &str,
        turn: u64,
        failure: Failure,
        no_models: bool,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        if !no_models
            && self
                .thread_harness(thread_id)
                .is_some_and(crate::harness::Harness::allows_fresh_fallback)
            && let Some(retry_info) = self.turns.working_turn(thread_id).and_then(|active| {
                let mc = active.move_commit.as_ref()?;
                (active.turn == turn
                    && matches!(active.dispatch, TurnDispatch::WaitingForSession)
                    && mc.shared_resume
                    && !mc.retried_fresh
                    && !mc.committed)
                    .then(|| {
                        (
                            active.cwd.clone(),
                            active.harness_command,
                            mc.from_harness_name.clone(),
                            mc.to_harness_name.clone(),
                            mc.had_needs_history,
                        )
                    })
            })
        {
            let (cwd, harness_command, from_name, to_name, had_needs_history) = retry_info;
            let prior_handoff_kind = self
                .recorded()
                .meta(thread_id)
                .ok()
                .flatten()
                .and_then(|m| m.effective_handoff_kind());
            let handoff_prompt = if had_needs_history || harness_command {
                None
            } else {
                let kind = prior_handoff_kind.map_or(HandoffKind::Harness, |cur| cur.combine(HandoffKind::Harness));
                self.render_handoff_for_turn(thread_id, turn, &cwd, &to_name, kind, Some(&from_name))
            };
            if let Some(active) = self.turns.working_turn_mut(thread_id) {
                active.existing_session_id = None;
                active.handoff_pending |= handoff_prompt.is_some();
                active.handoff_prompt = handoff_prompt;
                if let Some(mc) = active.move_commit.as_mut() {
                    mc.shared_resume = false;
                    mc.retried_fresh = true;
                }
            }
            let mcp_servers = self.mcp_servers_for_thread(thread_id);
            self.park_and_clear_pending_fork_discards(&HarnessKey::Thread(thread_id.to_string()));
            if let Some(harness) = self.thread_harness_mut(thread_id) {
                harness.ensure_session(thread_id, turn, &cwd, None, &mcp_servers);
            }
            self.sync_fallback_pid(&HarnessKey::Thread(thread_id.to_string()));
            return effects;
        }
        self.forget_given_instructions(thread_id, turn);
        if self.limited_slot(thread_id).is_some()
            && self
                .turns
                .working_turn(thread_id)
                .is_some_and(|active| active.turn == turn)
        {
            self.request_kill_for_thread(thread_id, "after its read-only session could not be verified");
        }
        let failure: Failure = if no_models {
            let empty = ModelCatalog {
                efforts: Default::default(),
                switches: Default::default(),
                supported: true,
                models: Vec::new(),
                default_model: None,
                modes: Vec::new(),
                forbidden: Vec::new(),
                access_source: None,
                requires_mode: false,
            };
            let instance = self.slot_instance_id(&HarnessKey::Thread(thread_id.to_string()));
            if let Some(id) = instance.as_deref()
                && !self.slot_is_stale(&HarnessKey::Thread(thread_id.into()))
            {
                self.apply_model_catalog(id, CatalogSource::Session(thread_id), empty, true, log, &mut effects);
            }
            self.no_model_message(instance.as_deref()).into()
        } else {
            failure
        };
        let never_began = no_models && self.thread_never_began(thread_id, turn);
        effects
            .broadcasts
            .extend(self.fail_turn(thread_id, turn, failure.clone(), log));
        if never_began {
            effects.broadcasts.extend(self.end_title_runs_for(thread_id, log));
            effects
                .broadcasts
                .extend(self.delete_record(thread_id, Some(&failure.message), log).broadcasts);
        }
        effects
    }

    /// Whether `turn`, still working, is the first of a thread with no
    /// harness session, nothing queued, and no change of Model or effort
    /// waiting, so the thread never began.
    fn thread_never_began(&self, thread_id: &str, turn: u64) -> bool {
        turn == 1
            && self
                .turns
                .working_turn(thread_id)
                .is_some_and(|active| active.turn == turn && active.launch.is_none())
            && !self.recorded().has_queued(thread_id)
            && !self.set_model_pending(thread_id)
            && !self.catalog.has_pending_effort(thread_id)
            && self
                .recorded()
                .meta(thread_id)
                .ok()
                .flatten()
                .is_some_and(|meta| meta.harness_session_id.is_none() && meta.latest_turn.is_none_or(|t| t <= 1))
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
            && !self.slot_is_stale(&HarnessKey::Thread(thread_id.into()))
            && !self.recorded().holds_old_session(thread_id)
            && let Some(ref inst_id) = instance_id
        {
            self.apply_model_catalog(
                inst_id,
                CatalogSource::Session(thread_id),
                cat,
                false,
                log,
                &mut effects,
            );
        }
        if let Some(t) = turn {
            let still_waiting = self
                .turns
                .working_prompt(thread_id, t)
                .is_some_and(|active| matches!(active.dispatch, TurnDispatch::WaitingForModel));
            if !still_waiting {
                if self.revert_stopped_model_switch(thread_id, t, model, log) {
                    effects.broadcasts.extend(self.mirror_switches(thread_id, false, log));
                }
                return effects;
            }
        }
        effects.extend(self.context_model_changed(thread_id));
        let (changes, saved) = self.save_model(thread_id, model, false);
        if let Err(err) = saved {
            store_failed(log, &err);
            if let Some(t) = turn {
                effects
                    .broadcasts
                    .extend(self.fail_turn(thread_id, t, UNSAVED_MESSAGE, log));
            } else if let Some(item) = self.catalog.take_set_model_on_session(thread_id)
                && let Some(peer_id) = item.peer_id
            {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: error_reply(ErrorCode::StorageError, &err),
                    subscribe: None,
                });
            }
            return effects;
        }
        let keeps_choices = turn.is_none() && changes.is_none() && self.catalog.has_pending_effort(thread_id);
        let turns_off = turn.is_none() && changes.is_some();
        effects.broadcasts.extend(changes);
        if turns_off {
            effects.broadcasts.extend(self.turn_switches_off(thread_id, log));
        }
        if !keeps_choices {
            self.catalog.forget_pending_effort(thread_id);
        }
        if let Some(t) = turn {
            if self
                .turns
                .working_prompt(thread_id, t)
                .is_some_and(|active| matches!(active.dispatch, TurnDispatch::WaitingForModel))
            {
                effects.broadcasts.extend(self.mirror_choices(thread_id, log));
                effects.broadcasts.extend(self.continue_after_setting(thread_id, log));
            }
        } else if let Some(item) = self.catalog.take_set_model_on_session(thread_id) {
            self.update_last_pick(Some(&item.instance_id), Some(model), Some(None), log);
            if !keeps_choices {
                effects.broadcasts.extend(self.mirror_choices(thread_id, log));
            }
            if let Some(peer_id) = item.peer_id {
                let harness_name = item
                    .requested_instance
                    .then(|| self.resolve_thread_harness_name(&item.instance_id, None));
                effects.replies.push(PeerReply {
                    peer_id,
                    message: WireReply::ModelSet {
                        thread: thread_id.to_string(),
                        model: model.to_string(),
                        instance: item.requested_instance.then_some(item.instance_id),
                        harness_name,
                        mode: None,
                    }
                    .into(),
                    subscribe: None,
                });
            }
        }
        effects
    }

    /// Sends a thread's session back to the Model its stopped turn found it
    /// on, when the turn's change of Model lands after the stop. Gives whether
    /// the session is back.
    fn revert_stopped_model_switch(&mut self, thread_id: &str, turn: u64, model: &str, log: &mut Log) -> bool {
        let Some(hold) = self.catalog.forget_unwatched_set_model(thread_id) else {
            return false;
        };
        if hold.reverting {
            if hold.model != model {
                let _ = log.write(
                    Event::Error,
                    "the harness did not take a thread's session back to its Model after a stopped change of Model",
                );
            }
            return hold.model == model;
        }
        let Some(back_to) = hold.revert_to.filter(|back_to| back_to != model) else {
            return false;
        };
        let Some(session_id) = self
            .thread_harness(thread_id)
            .and_then(|h| h.session_for_thread(thread_id))
            .map(str::to_string)
        else {
            return false;
        };
        if let Some(harness) = self.thread_harness_mut(thread_id) {
            harness.set_session_model(thread_id, Some(turn), &session_id, &back_to);
        }
        self.catalog.hold_for_model_revert(hold.instance_id, thread_id, back_to);
        false
    }

    fn on_model_set_failed(&mut self, thread_id: &str, turn: Option<u64>, message: &str, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        if let Some(t) = turn {
            if self.turns.working_prompt(thread_id, t).is_some() {
                effects
                    .broadcasts
                    .extend(self.fail_turn(thread_id, t, message.to_owned(), log));
            } else {
                if self
                    .catalog
                    .forget_unwatched_set_model(thread_id)
                    .is_some_and(|hold| hold.reverting)
                {
                    let _ = log.write(
                        Event::Error,
                        "the harness refused to take a thread's session back to its Model after a stopped change of Model",
                    );
                }
            }
        } else if let Some(item) = self.catalog.take_set_model_on_session(thread_id)
            && let Some(peer_id) = item.peer_id
        {
            effects.replies.push(PeerReply {
                peer_id,
                message: error_reply(ErrorCode::InvalidModel, message),
                subscribe: None,
            });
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
        self.note_steering(&thread_key);
        let slot_stale = self.harnesses.is_env_stale(&thread_key);
        if !slot_stale
            && !self.recorded().holds_old_session(thread_id)
            && let Some(catalog) = catalog
            && let Some(ref inst_id) = instance_id
        {
            self.apply_model_catalog(
                inst_id,
                CatalogSource::Session(thread_id),
                catalog,
                false,
                log,
                &mut effects,
            );
        }
        if !slot_stale
            && !self.recorded().holds_old_session(thread_id)
            && let Some(ref inst_id) = instance_id
            && let Some(harness) = self.thread_harness(thread_id)
            && let Some(session_id) = harness.session_for_thread(thread_id)
            && let Some(model) = harness.session_current_model(session_id).map(str::to_string)
            && (effort_changed || harness.session_effort(session_id).is_some())
        {
            let levels = harness.session_effort(session_id).map_or_default(|s| s.options.clone());
            self.note_efforts(inst_id, CatalogSource::Session(thread_id), &model, levels, log);
        }
        let meta = self.recorded().meta(thread_id).ok().flatten();
        let moving = meta.as_ref().filter(|meta| meta.has_pending_move());
        if !self.settling(thread_id) && moving.is_none() {
            let mut model_changed = false;
            if let Some(model) = current_model {
                let (changes, saved) = self.save_model(thread_id, &model, false);
                model_changed = changes.is_some();
                match saved {
                    Ok(()) => effects.broadcasts.extend(changes),
                    Err(err) => store_failed(log, &err),
                }
            }
            if model_changed {
                effects.extend(self.context_model_changed(thread_id));
                self.catalog.forget_pending_effort(thread_id);
                effects.broadcasts.extend(self.mirror_choices(thread_id, log));
            } else if effort_changed && !self.catalog.has_pending_effort(thread_id) {
                effects.broadcasts.extend(self.mirror_effort(thread_id, log));
            }
        }
        if let Some(mode) = current_mode {
            if meta.as_ref().is_none_or(|meta| meta.mode != mode) {
                self.invalidate_child_isolation(thread_id);
            }
            if let Some(meta) = moving {
                effects.broadcasts.extend(self.session_mode_before_move(
                    thread_id,
                    meta,
                    instance_id.as_deref(),
                    &mode,
                    log,
                ));
                return effects;
            }
            let prompt_sent = self.turns.working_turn(thread_id).is_none_or(|a| {
                matches!(
                    a.dispatch,
                    TurnDispatch::PromptInFlight { .. } | TurnDispatch::HarnessStarted { .. }
                )
            });
            // Ignore mode reports while a Lever-requested mode change is still settling.
            let settling_mode = self.catalog.has_mode_in_flight(thread_id);
            if !crate::factory::is_auto(&mode)
                && self.turns.working_turn(thread_id).is_none()
                && meta.as_ref().is_some_and(|meta| crate::factory::is_auto(&meta.mode))
            {
                return effects;
            }
            if prompt_sent && !settling_mode && !self.side_exceeds_parent(thread_id, &mode) {
                effects
                    .broadcasts
                    .extend(self.stop_images_on_mode_change(thread_id, &mode, log));
                effects
                    .broadcasts
                    .extend(self.stop_incompatible_delegates(thread_id, &mode, log));
                self.record().session_mode(thread_id, &mode, log);
                effects.broadcasts.push(thread_updated(
                    thread_id,
                    ThreadChange {
                        mode: Some(mode.clone()),
                        ..ThreadChange::default()
                    },
                ));
            }
        }
        effects
    }

    fn session_mode_before_move(
        &mut self,
        thread_id: &str,
        meta: &ThreadMeta,
        reporting: Option<&str>,
        mode: &str,
        log: &mut Log,
    ) -> Option<Broadcast> {
        let mut snapshot = meta.pending_move.clone()?;
        if reporting != Some(snapshot.from_instance.as_str()) {
            return None;
        }
        self.record().mode_before_move(thread_id, mode, log);
        snapshot.mode = Some(mode.to_string());
        let pending = self.pending_move_wire(
            &snapshot,
            &meta.harness_instance,
            &meta.harness_name,
            meta.model.as_deref(),
            &meta.mode,
        );
        Some(thread_updated(
            thread_id,
            ThreadChange {
                pending_move: Some(Some(pending)),
                ..ThreadChange::default()
            },
        ))
    }

    fn on_mode_set(&mut self, thread_id: &str, turn: Option<u64>, log: &mut Log) -> Effects {
        if let Some(turn) = turn
            && let Some(active) = self.turns.working_prompt_mut(thread_id, turn)
            && matches!(active.dispatch, TurnDispatch::WaitingForMode)
        {
            active.auto_verified = active.mode == "auto";
            return Effects {
                broadcasts: self.continue_after_setting(thread_id, log),
                replies: Vec::new(),
            };
        }
        self.catalog.mode_settled(thread_id);
        if turn.is_none() {
            return self.finish_set_mode(thread_id, None, log);
        }
        Effects::default()
    }

    fn on_mode_set_failed(&mut self, thread_id: &str, turn: Option<u64>, message: &str, log: &mut Log) -> Effects {
        self.catalog.mode_settled(thread_id);
        match turn {
            Some(turn) => Effects {
                broadcasts: if self.turns.working_prompt(thread_id, turn).is_some_and(|active| {
                    crate::factory::is_auto(&active.mode)
                        && matches!(
                            active.dispatch,
                            TurnDispatch::WaitingForMode | TurnDispatch::ChoosingAccess
                        )
                }) {
                    self.choose_access(thread_id, turn, message, log)
                } else {
                    self.fail_turn(thread_id, turn, message.to_owned(), log)
                },
                replies: Vec::new(),
            },
            None => self.finish_set_mode(thread_id, Some(message), log),
        }
    }

    fn on_choice_set(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Effects {
        self.catalog.forget_pending_effort(thread_id);
        if self.turns.working_prompt(thread_id, turn).is_some_and(|a| {
            matches!(
                a.dispatch,
                TurnDispatch::WaitingForEffort | TurnDispatch::WaitingForSwitches
            )
        }) {
            return Effects {
                broadcasts: self.continue_after_setting(thread_id, log),
                replies: Vec::new(),
            };
        }
        self.catalog.mode_settled(thread_id);
        Effects::default()
    }

    fn on_switches_changed(&mut self, thread_id: &str, typed: bool, note: Option<&str>, log: &mut Log) -> Effects {
        let mut broadcasts = Vec::new();
        if !self.catalog.has_pending_effort(thread_id) {
            broadcasts.extend(self.mirror_switches(thread_id, typed, log));
        }
        if let Some(note) = note {
            let after_turn = !self.turns.has_working_turn(thread_id);
            broadcasts.extend(self.record_note(thread_id, SWITCH_OFF_SOURCE, note, after_turn, log));
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_choice_set_failed(&mut self, thread_id: &str, turn: u64, message: &str, log: &mut Log) -> Effects {
        self.catalog.forget_pending_effort(thread_id);
        self.catalog.mode_settled(thread_id);
        let mut broadcasts = self.fail_turn(thread_id, turn, message.to_owned(), log);
        // Mirror what the harness is actually set to so the next turn does not retry the rejected choice.
        broadcasts.extend(self.mirror_choices(thread_id, log));
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_efforts_probed(
        &mut self,
        key: &HarnessKey,
        target: EffortTarget,
        result: Result<Vec<EffortOption>, String>,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        let Some(instance_id) = self.slot_instance_id(key) else {
            return effects;
        };
        let EffortTarget { cwd: dir, model } = &target;
        let (folder, waiting) = self.catalog.take_efforts_waiters(&instance_id, &target);
        if self.harnesses.is_env_stale(key) || self.any_free_models_stale_for(&instance_id) {
            let msg = "Lever is restarting the harness after its settings changed; try again when active turns finish.";
            for peer_id in waiting {
                effects.replies.push(PeerReply {
                    peer_id,
                    message: error_reply(ErrorCode::Working, msg),
                    subscribe: None,
                });
            }
            return effects;
        }
        let message = match result {
            Ok(levels) => {
                let reply = efforts_reply(Some(&instance_id), model, &levels);
                self.note_efforts(
                    &instance_id,
                    CatalogSource::Probe(dir, folder),
                    model,
                    levels.clone(),
                    log,
                );
                effects
                    .broadcasts
                    .extend(self.reconcile_tentative_efforts(&instance_id, &target, &levels, log));
                reply
            }
            Err(message) => error_reply(ErrorCode::HarnessError, &message),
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

    fn context_model_changed(&mut self, thread: &str) -> Effects {
        let key = HarnessKey::Thread(thread.to_owned());
        self.cancel_compaction(&key);
        let Some(session) = self
            .thread_harness(thread)
            .and_then(|h| h.session_for_thread(thread))
            .map(str::to_owned)
        else {
            return Effects::default();
        };
        self.on_context(&key, &session, None)
    }

    fn on_compaction(
        &mut self,
        key: &HarnessKey,
        session: &str,
        id: Option<String>,
        status: CompactionStatus,
        log: &mut Log,
    ) -> Effects {
        let mut effects = Effects::default();
        if let Some(thread) = key.thread_id()
            && self.thread_harness(thread).and_then(|h| h.session_for_thread(thread)) == Some(session)
        {
            let decision = match self.harnesses.context_mut(key) {
                Some(context) => context.compaction(session, id.clone(), status),
                None => super::compaction::CompactionDecision {
                    accepted: true,
                    completed: status == CompactionStatus::Completed,
                },
            };
            if !decision.accepted {
                return effects;
            }
            let turn = self
                .turns
                .working_turn_number(thread)
                .or_else(|| self.recorded().latest_turn(thread).ok().flatten().map(|(t, _, _)| t));
            if let Some(turn) = turn {
                effects
                    .broadcasts
                    .extend(self.record().break_thought(thread, turn, log));
                let state = CompactionState::from(status);
                if let Some(event) = self.record().compaction(thread, turn, id.as_deref(), &state, log) {
                    effects.broadcasts.push(event);
                }
            }
            if !decision.completed {
                return effects;
            }
            self.drop_thread_capture_sessions(thread);
        }
        effects.extend(self.on_context(key, session, None));
        effects
    }

    fn on_context(&mut self, key: &HarnessKey, session: &str, usage: Option<ContextUsage>) -> Effects {
        let mut effects = Effects::default();
        let Some(thread) = key.thread_id() else { return effects };
        let Some(harness) = self.thread_harness(thread) else {
            return effects;
        };
        if harness.session_for_thread(thread) != Some(session) || self.limited_slot(thread).is_some() {
            return effects;
        }
        let Some(context) = self.harnesses.context_mut(key) else {
            return effects;
        };
        if context.update(session, usage)
            && let Some(commands) = self.catalog.commands_for(thread)
            && commands.iter().any(shows_usage)
        {
            effects.broadcasts.push(Broadcast {
                thread_id: thread.into(),
                message: WireEvent::Commands {
                    thread: Some(thread.into()),
                    instance: self.slot_instance_id(key),
                    commands: self.commands_with_context(thread, commands),
                }
                .into(),
            });
        }
        effects
    }

    fn on_commands(&mut self, key: &HarnessKey, thread_id: Option<String>, commands: Vec<HarnessCommand>) -> Effects {
        let mut effects = Effects::default();
        let instance_id = self.slot_instance_id(key);
        match thread_id {
            Some(thread_id) => {
                let session = self
                    .thread_harness(&thread_id)
                    .and_then(|h| h.session_for_thread(&thread_id))
                    .map(str::to_owned);
                if key.thread_id() == Some(&thread_id)
                    && let Some(context) = self.harnesses.context_mut(key)
                {
                    context.advertised(session.as_deref(), &commands);
                }
                if self.catalog.note_thread_commands(&thread_id, commands).is_some() {
                    effects.broadcasts.push(Broadcast {
                        thread_id: thread_id.clone(),
                        message: WireEvent::Commands {
                            thread: Some(thread_id.clone()),
                            instance: instance_id.clone(),
                            commands: self.commands_with_context(
                                &thread_id,
                                self.catalog.commands_for(&thread_id).unwrap_or_default(),
                            ),
                        }
                        .into(),
                    });
                }
            }
            None => {
                if let Some(inst_id) = instance_id
                    && let Some(commands) = self.catalog.note_instance_commands(&inst_id, commands)
                {
                    effects.broadcasts.push(Broadcast {
                        thread_id: ACTIVITY.to_string(),
                        message: WireEvent::Commands {
                            thread: None,
                            instance: Some(inst_id.clone()),
                            commands: commands_wire(commands),
                        }
                        .into(),
                    });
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
            .waiting_requests_by_id()
            .find(|(_, w)| w.thread_id == thread_id && w.target == super::turns::RequestTarget::Harness(handle))
            .map(|(id, _)| id.clone());
        let mut effects = Effects::default();
        if let Some(id) = id {
            effects.broadcasts = self.record().request_ended(&id, RequestState::Withdrawn, None, log);
        }
        effects
    }

    fn on_subagent_message(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        title: Option<&str>,
        (role, text, begins): (&str, &str, bool),
        log: &mut Log,
    ) -> Effects {
        let mut broadcasts = Vec::new();
        let Some((turn, sub)) = self.ensure_subagent(thread_id, harness_subagent_id, title, None, &mut broadcasts, log)
        else {
            return Effects::default();
        };
        let begins = begins || role == "prompt" && self.recorded().subagent_acted_on_prompt(&sub.id);
        // Flush any prior message's buffered tail first so message ordering stays exact.
        broadcasts.extend(
            self.record()
                .flush_subagent_text(thread_id, turn, &sub.id, (!begins).then_some(role), log),
        );
        broadcasts.extend(
            self.record()
                .subagent_text(thread_id, turn, &sub.id, (role, text, begins), log),
        );
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_subagent_act(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        source: SubagentActSource<'_>,
        harness_call_id: &str,
        fields: super::shares::ShareActFields<'_>,
        log: &mut Log,
    ) -> Effects {
        let super::shares::ShareActFields {
            kind,
            title,
            state,
            detail: _,
        } = fields;
        let mut broadcasts = Vec::new();
        let (turn, sub_id) = match source {
            SubagentActSource::Recorded(turn, id) => (turn, id),
            SubagentActSource::Session(subagent_title) => {
                if let Some(owner) = self
                    .turns
                    .report_command(thread_id, Some(harness_subagent_id), harness_call_id)
                    && owner.turn().is_none()
                    && !(state == Some(&ActState::Working)
                        && self
                            .recorded()
                            .working_subagent_of_session(thread_id, harness_subagent_id)
                            .is_some())
                {
                    self.hold_report_command(thread_id, Some(harness_subagent_id), harness_call_id, state, owner);
                    return Effects::default();
                }
                let Some((turn, sub)) = self.ensure_subagent(
                    thread_id,
                    harness_subagent_id,
                    subagent_title,
                    Some(harness_call_id),
                    &mut broadcasts,
                    log,
                ) else {
                    if let Some(owner) = self.recorded().report_helper(thread_id, harness_subagent_id) {
                        let helper = Some(harness_subagent_id);
                        if kind == Some("command") || state == Some(&ActState::Background) {
                            self.open_report_command(thread_id, helper, harness_call_id, state, owner);
                        } else {
                            self.hold_report_command(thread_id, helper, harness_call_id, state, owner);
                        }
                    }
                    return Effects::default();
                };
                (turn, sub.id)
            }
        };
        self.observe_command(thread_id, turn, Some(&sub_id), harness_call_id, fields);
        if matches!(
            state,
            Some(ActState::Done | ActState::Failed | ActState::Stopped | ActState::Background)
        ) {
            self.check_thread_processes(thread_id);
        }
        let target = super::shares::ShareActTarget {
            thread_id,
            scope_id: &sub_id,
            turn,
            harness_call_id,
            is_new: false,
        };
        let image = title.is_some_and(|t| crate::mcp::image_tool_act(kind.unwrap_or("other"), t))
            && !self.recorded().has_subagent_act(&sub_id, harness_call_id);
        let call_key = (thread_id.to_string(), format!("{sub_id}:{harness_call_id}"));
        if title.is_some_and(crate::fulcrum::is_input_tool_title) {
            self.turns.shares_mut().suppress_input_act(call_key);
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        if self.turns.shares_mut().suppress_image_act(&target, image)
            || self.turns.shares().input_act_suppressed(&call_key)
        {
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        let (safe_detail, is_share) = self.turns.shares_mut().sanitize_act_detail(target, fields);
        let patch = SubagentActPatch {
            subagent_id: &sub_id,
            thread_id,
            harness_call_id,
            kind,
            title,
            state,
            detail: safe_detail.as_deref(),
            replace_detail: is_share,
        };
        let moved = state.is_some_and(|state| {
            self.track_harness_command(
                thread_id,
                turn,
                Some((&sub_id, harness_subagent_id)),
                harness_call_id,
                state,
            )
        });
        if let Some((act, event)) = self.record().subagent_harness_act(&patch, turn, log) {
            broadcasts.push(event);
            self.show_capture_of_act(thread_id, harness_call_id, act);
        }
        if moved {
            broadcasts.push(thread_updated(thread_id, ThreadChange::default()));
            self.work_beside_a_turn_ended(thread_id);
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn prompt_activity(&mut self, thread: &str, log: &mut Log) -> Vec<Broadcast> {
        if self.activity_can_confirm_prompt(thread)
            && let Some(turn) = self.turns.working_turn_number(thread)
        {
            self.record().private_prompt_accepted(thread, turn, log);
        }
        self.record().handoff_delivered(thread, log)
    }

    fn on_text_chunk(&mut self, thread_id: &str, text: &str, log: &mut Log) -> Effects {
        let mut broadcasts = Vec::new();
        let Some(turn) = self.turn_for_session_update(thread_id, true, &mut broadcasts, log) else {
            return Effects::default();
        };
        broadcasts.extend(self.prompt_activity(thread_id, log));
        broadcasts.extend(self.record().answer_text(thread_id, turn, text, log));
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_thought_chunk(
        &mut self,
        thread_id: &str,
        harness_thought_id: Option<&str>,
        text: &str,
        log: &mut Log,
    ) -> Effects {
        if text.is_empty() {
            return Effects::default();
        }
        let mut broadcasts = Vec::new();
        let Some(turn) = self.turn_for_session_update(thread_id, true, &mut broadcasts, log) else {
            return Effects::default();
        };
        broadcasts.extend(self.prompt_activity(thread_id, log));
        broadcasts.extend(
            self.record()
                .thought_text(thread_id, turn, harness_thought_id, text, log),
        );
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    pub(super) fn record_process_changes(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        for (thread, change) in self.process_changes() {
            if let Some(command) = &change.tracked_by {
                self.turns.transfer_command_stop(&thread, &change.call, command);
            }
            let (turn, subagent, title) = if let Some((owner, title)) = change.start {
                if self.ending_process_group(&thread) {
                    continue;
                }
                (owner.turn, owner.helper, Some(title))
            } else if let Some((turn, sub)) = self.recorded().command_owner(&thread, &change.call) {
                (turn, sub, None)
            } else {
                continue;
            };
            let moved = self.track_command(&thread, turn, subagent.as_deref(), &change.call, &change.state);
            let patch = ActPatch {
                thread_id: &thread,
                turn_number: turn,
                harness_call_id: &change.call,
                is_new: true,
                kind: title.as_ref().map(|_| "command"),
                title: title.as_deref(),
                state: Some(&change.state),
                detail: change.detail.as_deref(),
                replace_detail: true,
            };
            effects
                .broadcasts
                .extend(self.record().command_state(&patch, subagent.as_deref(), log));
            if moved {
                effects
                    .broadcasts
                    .push(thread_updated(&thread, ThreadChange::default()));
                self.work_beside_a_turn_ended(&thread);
            }
        }
        effects.extend(self.finish_stopped_groups(log));
        effects
    }

    pub(super) fn finish_stopped_groups(&mut self, log: &mut Log) -> Effects {
        let mut effects = Effects::default();
        for thread in self.stopped_command_groups() {
            effects.extend(self.end_thread_processes(&thread, ProcessEnd::Stop, log));
        }
        effects
    }

    fn on_act_output(&mut self, thread_id: &str, harness_call_id: &str, text: &str, log: &mut Log) -> Effects {
        if text.is_empty() {
            return Effects::default();
        }
        let Some(turn) = self.turns.working_turn_number(thread_id) else {
            return Effects::default();
        };
        let mut broadcasts = Vec::new();
        if let Some(event) = self.record().act_output(thread_id, turn, harness_call_id, text, log) {
            broadcasts.push(event);
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_act(
        &mut self,
        thread_id: &str,
        harness_call_id: &str,
        is_new: bool,
        launch_turn: Option<u64>,
        fields: super::shares::ShareActFields<'_>,
        log: &mut Log,
    ) -> Effects {
        let super::shares::ShareActFields {
            kind,
            title,
            state,
            detail,
        } = fields;
        // Only a new act (`is_new`) wakes an idle post-subagent thread; updates go to the existing turn.
        let mut broadcasts = Vec::new();
        if is_new || matches!(state, Some(ActState::Done | ActState::Failed | ActState::Stopped)) {
            self.turns.clear_deferred_background(thread_id, harness_call_id);
        }
        let background = if launch_turn.is_some() {
            launch_turn
        } else if is_new {
            None
        } else if let Some(owner) = self.turns.report_command(thread_id, None, harness_call_id) {
            let Some(turn) = owner.turn() else {
                self.hold_report_command(thread_id, None, harness_call_id, state, owner);
                return Effects::default();
            };
            Some(turn)
        } else if let Some(turn) = self.turns.command_turn(thread_id, harness_call_id, None) {
            Some(turn)
        } else if state == Some(&ActState::Background) || self.turns.has_unrecorded_report(thread_id) {
            match self.recorded().act_of_call(thread_id, None, harness_call_id) {
                Ok(place) => place.map(|act| act.turn),
                Err(error) => {
                    if state == Some(&ActState::Background) {
                        self.turns.defer_background(thread_id, harness_call_id);
                    }
                    store_failed(log, &error);
                    return Effects::default();
                }
            }
        } else {
            None
        };
        let turn = if let Some(turn) = background {
            turn
        } else {
            if !is_new && let Some(owner) = self.turns.unrecorded_report(thread_id) {
                self.hold_report_command(thread_id, None, harness_call_id, state, owner);
                return Effects::default();
            }
            let Some(turn) = self.turn_for_session_update(thread_id, is_new, &mut broadcasts, log) else {
                if is_new
                    && (kind == Some("command") || state == Some(&ActState::Background))
                    && let Some(owner) = self.turns.unrecorded_report(thread_id)
                {
                    self.open_report_command(thread_id, None, harness_call_id, state, owner);
                }
                return Effects::default();
            };
            broadcasts.extend(self.prompt_activity(thread_id, log));
            broadcasts.extend(self.record().break_thought(thread_id, turn, log));
            turn
        };
        self.observe_command(thread_id, turn, None, harness_call_id, fields);
        let target = super::shares::ShareActTarget {
            thread_id,
            scope_id: "",
            turn,
            harness_call_id,
            is_new,
        };
        let image = is_new
            && title.is_some_and(|t| crate::mcp::image_tool_act(kind.unwrap_or("other"), t))
            && !self.recorded().has_act(thread_id, turn, harness_call_id);
        let call_key = (thread_id.to_string(), harness_call_id.to_string());
        if title.is_some_and(crate::fulcrum::is_input_tool_title) {
            if !is_new {
                self.record()
                    .discard_live_act_output_for_call(thread_id, turn, harness_call_id);
            }
            self.turns.shares_mut().suppress_input_act(call_key);
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        if self.turns.shares_mut().suppress_image_act(&target, image)
            || self.turns.shares().input_act_suppressed(&call_key)
        {
            return Effects {
                broadcasts,
                replies: Vec::new(),
            };
        }
        let finishing = matches!(state, Some(ActState::Done | ActState::Failed | ActState::Stopped));
        let live_tail = if finishing {
            self.record()
                .take_live_act_output_for_call(thread_id, turn, harness_call_id)
        } else {
            None
        };
        let effective_fields = super::shares::ShareActFields {
            kind,
            title,
            state,
            detail: detail.or(live_tail.as_deref()),
        };
        let (safe_detail, is_share) = self.turns.shares_mut().sanitize_act_detail(target, effective_fields);
        if is_share {
            self.record()
                .discard_live_act_output_for_call(thread_id, turn, harness_call_id);
        }
        let patch = ActPatch {
            thread_id,
            turn_number: turn,
            harness_call_id,
            is_new: is_new || background.is_some(),
            kind,
            title,
            state,
            detail: safe_detail.as_deref(),
            replace_detail: is_share,
        };
        let moved =
            state.is_some_and(|state| self.track_harness_command(thread_id, turn, None, harness_call_id, state));
        if let Some((act, event)) = self.record().harness_act(&patch, log) {
            broadcasts.push(event);
            self.show_capture_of_act(thread_id, harness_call_id, act);
            broadcasts.extend(self.record().child_task_activity(thread_id, log));
        }
        if moved {
            broadcasts.push(thread_updated(thread_id, ThreadChange::default()));
            self.work_beside_a_turn_ended(thread_id);
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    fn on_title_updated(&mut self, thread_id: &str, title: &str, log: &mut Log) -> Effects {
        if self.secret_files().private_on_this_machine(title) {
            return Effects::default();
        }
        // A title the person or a Model wrote stands over the harness's own.
        match self.record().title(thread_id, title, crate::store::TitleBy::Harness) {
            Ok(true) => {}
            Ok(false) => return Effects::default(),
            Err(err) => {
                self.record().could_not_save(thread_id, &err, log);
                return Effects::default();
            }
        }
        Effects {
            broadcasts: vec![thread_updated(
                thread_id,
                ThreadChange {
                    title: Some(title.to_string()),
                    ..ThreadChange::default()
                },
            )],
            replies: Vec::new(),
        }
    }

    fn on_prompt_finished(&mut self, thread_id: &str, turn: u64, mut outcome: TurnOutcome, log: &mut Log) -> Effects {
        match &outcome {
            TurnOutcome::Done => self.record().private_prompt_accepted(thread_id, turn, log),
            TurnOutcome::Failed(failure) if failure.prompt_refused => {
                if let Some(request) = self
                    .turns
                    .working_prompt_mut(thread_id, turn)
                    .and_then(|active| active.private_input.take())
                {
                    self.secret_files().finish_input(&request, "undelivered");
                }
            }
            _ => {}
        }
        if self
            .turns
            .working_turn(thread_id)
            .is_none_or(|active| active.turn != turn)
        {
            return Effects {
                broadcasts: self.finish_waiting_prompt(thread_id, turn, outcome, log),
                replies: Vec::new(),
            };
        }
        if matches!(outcome, TurnOutcome::Stopped) && self.limited_slot(thread_id).is_some() {
            self.request_kill_for_thread(thread_id, "after its read-only turn stopped");
        }
        let mut handoff_broadcasts = Vec::new();
        let key = HarnessKey::Thread(thread_id.into());
        let implicit_compaction = self
            .harnesses
            .context_mut(&key)
            .is_some_and(|ctx| ctx.finish(turn, &mut outcome));
        if matches!(outcome, TurnOutcome::Done) {
            handoff_broadcasts = self.record().handoff_delivered(thread_id, log);
            if implicit_compaction
                && self
                    .harnesses
                    .instance_of(&key)
                    .and_then(|id| self.instance_config(id))
                    .is_some_and(|inst| inst.kind.may_omit_compaction_boundary())
                && let Some(active) = self.turns.working_turn(thread_id)
                && let TurnDispatch::PromptInFlight { session_id } = &active.dispatch
                && self
                    .thread_harness(thread_id)
                    .and_then(|h| h.session_for_thread(thread_id))
                    == Some(session_id)
            {
                let session = session_id.clone();
                let usage = self
                    .harnesses
                    .context(&key)
                    .and_then(super::compaction::LiveContext::usage_after_compact);
                self.drop_thread_capture_sessions(thread_id);
                handoff_broadcasts.extend(self.record().settle_compactions(
                    thread_id,
                    turn,
                    &CompactionState::Completed,
                    log,
                ));
                handoff_broadcasts.extend(self.on_context(&key, &session, usage).broadcasts);
            }
        }
        if !matches!(outcome, TurnOutcome::Done) || self.recorded().stop_stands(thread_id) {
            self.cancel_compaction(&key);
        }
        let taken = self.turns.take_working_turn(thread_id);
        let unsaved = taken.as_ref().is_some_and(|active| active.unsaved);
        let move_handoff_pending = taken
            .as_ref()
            .is_some_and(|active| active.handoff_pending && active.move_commit.is_some());
        let outcome = match outcome {
            TurnOutcome::Done if unsaved => TurnOutcome::Failed(UNSAVED_MESSAGE.into()),
            other => other,
        };
        let mut broadcasts = handoff_broadcasts;
        broadcasts.extend(self.withdraw_requests(
            |w| {
                w.thread_id == thread_id && w.turn == turn && matches!(w.target, super::turns::RequestTarget::Bridge(_))
            },
            log,
        ));
        broadcasts.extend(self.withdraw_waiting_shares(
            |w| w.thread_id == thread_id && w.turn == turn,
            "The turn ended before the share request was answered.",
        ));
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
        self.cancel_turn_work(
            thread_id,
            turn,
            "The turn ended before the capture finished.",
            "The turn ended before the action finished.",
        );
        match outcome {
            TurnOutcome::Done => {
                broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Done, None, log));
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: turn_ended(TurnEnd::Done, thread_id, turn),
                });
                broadcasts.extend(self.suggest_after_turn(&key, turn));
                if turn == 1 {
                    broadcasts.extend(self.ask_for_first_title(
                        thread_id,
                        super::titles::FirstTitleAt::FirstTurnDone,
                        log,
                    ));
                }
            }
            TurnOutcome::Stopped => {
                // Drop capture sessions when the prompt was never ingested.
                self.drop_thread_capture_sessions(thread_id);
                broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Stopped, None, log));
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: turn_ended(TurnEnd::Stopped, thread_id, turn),
                });
            }
            TurnOutcome::Failed(failure) => {
                let msg = failure.message;
                self.drop_thread_capture_sessions(thread_id);
                if move_handoff_pending {
                    match self.record().mark_thread_move_failed(thread_id, turn, &msg) {
                        Ok(Some(rec)) => broadcasts.push(thread_moved(thread_id, rec.to_wire())),
                        Ok(None) => {}
                        Err(err) => store_failed(log, &err),
                    }
                }
                self.note_failure(thread_id, turn, failure.cause, failure.resets_at, failure.ours, log);
                broadcasts.extend(self.end_turn(thread_id, turn, TurnState::Failed, Some(&msg), log));
                broadcasts.push(self.recorded().turn_unanswered(thread_id, turn, Some(&msg)));
            }
        }
        Effects {
            broadcasts,
            replies: self.drain_peer_replies(),
        }
    }
}
