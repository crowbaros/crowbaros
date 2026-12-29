use super::turns::{RequestTarget, TurnDispatch, Waiting, WorkingTurn};
use super::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, ok_reply, thread_updated};
use super::{HarnessKey, Service};
use crate::log::Log;
use crate::store::NewRequest;
use crowbar_protocol::lever::{CHOOSE_ACCESS, ErrorCode, RequestState, TurnOrigin, full_mode_name};

const REMEMBER: &str = "remember-";

impl Service {
    pub(super) fn handle_remember_mode(
        &mut self,
        instance: &str,
        cwd: Option<&str>,
        model: Option<&str>,
        mode: &str,
    ) -> RequestOutcome {
        if let Err(outcome) = self.resolve_query_instance(Some(instance)) {
            return outcome;
        }
        let dir = self.models_dir(instance, cwd);
        if mode == "auto"
            || self.auto_unavailable(instance, &dir, model).is_none()
            || !self.model_catalog(instance, &dir).is_some_and(|catalog| {
                catalog.modes.iter().any(|id| id == mode) && !catalog.forbidden.iter().any(|id| id == mode)
            })
        {
            return error_outcome(ErrorCode::InvalidMode, "Check the access choices this harness offers.");
        }
        if let Err(outcome) = self.check_mode(Some(instance), cwd, mode) {
            return outcome;
        }
        match self.save_remembered_mode(instance, mode) {
            Ok(broadcast) => RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts: vec![broadcast],
            },
            Err(outcome) => outcome,
        }
    }

    fn save_remembered_mode(&mut self, instance: &str, mode: &str) -> Result<Broadcast, RequestOutcome> {
        if !self.settings_file_unchanged() {
            return Err(error_outcome(
                ErrorCode::Refused,
                "Lever Settings changed. Check the harness and try again.",
            ));
        }
        let mut next = self.instances.settings().clone();
        next.new_thread
            .remembered_modes
            .insert(instance.to_owned(), mode.to_owned());
        self.instances
            .save_settings(next)
            .map_err(|error| error_outcome(ErrorCode::StorageError, &error))?;
        Ok(self.instances_broadcast())
    }

    pub(super) fn restore_access_choices(&mut self) {
        for (thread, turn) in self.recorded().held_access().unwrap_or_default() {
            let Ok(Some(meta)) = self.recorded().meta(&thread) else {
                continue;
            };
            let Ok(Some(mut saved)) = self.recorded().thread_turns(&thread, turn, turn) else {
                continue;
            };
            let Some(message) = saved.turns.pop() else { continue };
            let Some(record) = message
                .requests
                .into_iter()
                .find(|request| request.kind == CHOOSE_ACCESS && request.state == RequestState::Waiting)
            else {
                continue;
            };
            let mut active = WorkingTurn::harness(turn, meta.clone(), TurnDispatch::ChoosingAccess);
            active.message = message.message;
            active.from_person = message.origin.is_none();
            active.desired_model.clone_from(&meta.model);
            active.desired_effort.clone_from(&meta.effort);
            active.desired_switches.clone_from(&meta.switches);
            active.user_images = message.images;
            active.user_documents = message.documents;
            active.delegate = message.delegate;
            if let Some(kind) = meta.effective_handoff_kind() {
                active.handoff_prompt = self.render_handoff_for_turn(
                    &thread,
                    turn,
                    &active.cwd,
                    &meta.harness_name,
                    kind,
                    meta.handoff_from_harness.as_deref(),
                );
                active.handoff_pending = active.handoff_prompt.is_some();
            }
            self.turns.begin_working_turn(thread.clone(), active);
            self.turns.hold_request(
                record.id.clone(),
                Waiting {
                    thread_id: thread,
                    turn,
                    record,
                    target: RequestTarget::Access,
                },
            );
        }
    }

    pub(super) fn choose_access(&mut self, thread: &str, turn: u64, reason: &str, log: &mut Log) -> Vec<Broadcast> {
        let reason = if super::requests::can_record_scope(reason) {
            self.secret_files().redact(thread, reason).into_owned()
        } else {
            crowbar_protocol::lever::HARNESS_WITHOUT_AUTO.to_owned()
        };
        let Some(active) = self.turns.working_turn(thread).filter(|a| a.turn == turn) else {
            return Vec::new();
        };
        if matches!(active.dispatch, TurnDispatch::ChoosingAccess) {
            return Vec::new();
        }
        let reminder = !active.from_person
            && self
                .recorded()
                .thread_turns(thread, turn, turn)
                .ok()
                .flatten()
                .is_some_and(|saved| saved.turns.first().is_some_and(|t| t.origin == Some(TurnOrigin::Wait)));
        if active.launch.is_some()
            || active.delivery.is_some()
            || active.task_context.is_some()
            || active.recovery.is_some()
            || !active.from_person && !reminder
        {
            return self.fail_turn(thread, turn, reason, log);
        }
        let Ok(Some(meta)) = self.recorded().meta(thread) else {
            return self.fail_turn(thread, turn, "Could not read the thread’s access.", log);
        };
        let instance = &meta.harness_instance;
        let catalog = self.model_catalog(instance, &self.models_dir(instance, Some(&meta.cwd)));
        let modes = catalog.filter(|c| !c.modes.is_empty()).map_or_else(
            || self.instance_known_modes(instance).to_vec(),
            |c| c.modes.iter().map(String::as_str).collect(),
        );
        let offered: Vec<_> = modes
            .into_iter()
            .filter(|mode| {
                *mode != "auto"
                    && self.check_mode(Some(instance), Some(&meta.cwd), mode).is_ok()
                    && !self.side_exceeds_parent(thread, mode)
                    && !catalog.is_some_and(|c| c.forbidden.iter().any(|id| id == mode))
            })
            .collect();
        let mut answers: Vec<_> = offered
            .iter()
            .map(|mode| (mode.to_string(), full_mode_name(mode)))
            .collect();
        answers.extend(offered.iter().map(|mode| {
            (
                format!("{REMEMBER}{mode}"),
                format!("{} · remember", full_mode_name(mode)),
            )
        }));
        let detail = if answers.is_empty() {
            format!("{reason}\nNo other modes are available. Stop to keep the message in this thread.")
        } else {
            format!(
                "{reason}\nYour message is waiting. Remember applies to new threads on {}.",
                meta.harness_name
            )
        };
        let request = NewRequest {
            thread_id: thread,
            turn_number: turn,
            act: None,
            subagent: None,
            kind: CHOOSE_ACCESS,
            title: "Choose access",
            detail: Some(&detail),
            path: None,
            answers: &answers,
            questions: &[],
        };
        match self.record().request_waits(&request, RequestTarget::Access, log) {
            Ok(event) => {
                if let Some(active) = self.turns.working_turn_mut(thread) {
                    active.dispatch = TurnDispatch::ChoosingAccess;
                }
                vec![event]
            }
            Err((_, error)) => self.fail_turn(thread, turn, error, log),
        }
    }

    pub(super) fn answer_access(
        &mut self,
        thread: &str,
        turn: u64,
        request: &str,
        answer: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        let Some(active) = self
            .turns
            .working_turn(thread)
            .filter(|a| a.turn == turn && matches!(a.dispatch, TurnDispatch::ChoosingAccess) && a.stop_asked.is_none())
        else {
            return error_outcome(ErrorCode::NoRequest, "That request no longer waits.");
        };
        let folder = active.folder;
        let Ok(Some(meta)) = self.recorded().meta(thread) else {
            return error_outcome(ErrorCode::NoThread, "This thread is unavailable.");
        };
        let instance = &meta.harness_instance;
        let remembered = answer.strip_prefix(REMEMBER);
        let mode = remembered.unwrap_or(answer);
        if let Err(outcome) = self.check_mode(Some(instance), Some(&meta.cwd), mode) {
            return outcome;
        }
        if self.side_exceeds_parent(thread, mode) || !self.is_thread_instance_runnable(thread) {
            return error_outcome(ErrorCode::Refused, "This thread cannot use that access here.");
        }
        if self.forbidden_modes(instance, &meta.cwd).iter().any(|id| id == mode) {
            return error_outcome(ErrorCode::InvalidMode, "The harness no longer offers that access.");
        }
        let previous = remembered.map(|_| self.instances.settings().clone());
        let mut broadcasts = Vec::new();
        if remembered.is_some() {
            match self.save_remembered_mode(instance, mode) {
                Ok(broadcast) => broadcasts.push(broadcast),
                Err(outcome) => return outcome,
            }
        }
        let event = match self.record().choose_held_access(thread, turn, request, answer, mode) {
            Ok(record) => record,
            Err(error) => {
                if let Some(previous) = previous
                    && let Err(rollback) = self.instances.save_settings(previous)
                {
                    return error_outcome(ErrorCode::StorageError, &format!("{error} {rollback}"));
                }
                return error_outcome(ErrorCode::StorageError, &error);
            }
        };
        broadcasts.push(event);
        broadcasts.push(thread_updated(
            thread,
            ThreadChange {
                mode: Some(mode.to_owned()),
                ..Default::default()
            },
        ));
        broadcasts.extend(self.stop_incompatible_delegates(thread, mode, log));
        broadcasts.extend(self.stop_images_on_mode_change(thread, mode, log));
        if let Some(active) = self.turns.working_turn_mut(thread) {
            active.mode = mode.to_owned();
            active.dispatch = TurnDispatch::WaitingForInit;
        }
        if let Err(error) = self.ensure_harness(HarnessKey::Thread(thread.to_owned()), instance, log) {
            broadcasts.extend(self.fail_turn(thread, turn, error, log));
        } else {
            self.note_starting_session_folder(thread, folder);
            if self
                .thread_harness(thread)
                .is_some_and(|h| h.is_initialized() && !h.has_background_archive())
            {
                broadcasts.extend(self.dispatch_turn(thread, log));
            }
        }
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts,
        }
    }
}
