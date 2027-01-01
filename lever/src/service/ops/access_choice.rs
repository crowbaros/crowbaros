use crate::log::Log;
use crate::service::turns::{RequestTarget, TaskContext, TurnDispatch, Waiting, WorkingTurn};
use crate::service::wire::{Broadcast, RequestOutcome, ThreadChange, error_outcome, ok_reply, thread_updated};
use crate::service::{HarnessKey, Service};
use crate::store::HandoffKind;
use crowbar_protocol::lever::{CHOOSE_ACCESS, ErrorCode, RequestState};

const REMEMBER: &str = "remember-";

#[derive(serde::Serialize, serde::Deserialize)]
struct HeldAccess {
    folder: Option<crate::project::FolderFingerprint>,
    wait_spec: Option<String>,
    reminder_handoff: Option<Box<crate::service::reminder::ReminderHandoff>>,
    check_launch: bool,
    first: bool,
    handoff: bool,
    #[serde(default)]
    follow_up: bool,
    parked_assignment: Option<u64>,
    harness_command: Option<bool>,
    pending_move: Option<crate::service::turns::PendingMoveCommit>,
    had_share: bool,
    from_person: bool,
    #[serde(default)]
    scheduled_retry: bool,
    model: Option<String>,
    effort: Option<String>,
    effort_required: Option<bool>,
    switches: crowbar_protocol::lever::Switches,
}

fn history_source<'a>(
    current: Option<HandoffKind>,
    previous: Option<&'a str>,
    movement: Option<(bool, &'a str)>,
) -> Option<(HandoffKind, Option<&'a str>)> {
    match movement {
        Some((true, _)) => None,
        Some((false, from)) => Some((
            current.map_or(HandoffKind::Harness, |kind| kind.combine(HandoffKind::Harness)),
            Some(from),
        )),
        None => current.map(|kind| (kind, previous)),
    }
}

impl WorkingTurn {
    pub(in crate::service) fn access_binding(&self) -> Result<String, String> {
        let held = HeldAccess {
            folder: self.folder,
            wait_spec: self.wait_spec.clone(),
            reminder_handoff: self.reminder_handoff.clone(),
            check_launch: self.launch.is_some(),
            first: self.launch.as_ref().is_some_and(|launch| launch.session.is_some()),
            handoff: self.is_handoff(),
            follow_up: self.is_follow_up(),
            parked_assignment: self.parked_assignment(),
            harness_command: Some(self.harness_command),
            pending_move: self.move_commit.clone().filter(|pending| !pending.committed),
            had_share: self.share_prompt.is_some() || !self.share_images.is_empty() || !self.share_audits.is_empty(),
            from_person: self.from_person,
            scheduled_retry: self.scheduled_retry,
            model: self.desired_model.clone(),
            effort: self.desired_effort.clone(),
            effort_required: Some(self.effort_required),
            switches: self.desired_switches.clone(),
        };
        serde_json::to_string(&held).map_err(|e| e.to_string())
    }
}

impl Service {
    pub(in crate::service) fn handle_remember_mode(
        &mut self,
        instance: &str,
        cwd: Option<&str>,
        model: Option<&str>,
        mode: &str,
    ) -> RequestOutcome {
        if let Err(outcome) = self.resolve_saved_offer(instance) {
            return outcome;
        }
        let dir = self.models_dir(instance, cwd);
        if crowbar_protocol::lever::is_auto_mode(mode)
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

    pub(in crate::service) fn restore_unsent_turns(&mut self) {
        let reminders = self.recorded().unsent_reminders();
        for (thread, turn, binding) in self.recorded().held_access().unwrap_or_default() {
            if self.turns.has_working_turn(&thread) {
                continue;
            }
            let Ok(held) = serde_json::from_str::<HeldAccess>(&binding) else {
                continue;
            };
            if !held.from_person && reminders.is_err() {
                continue;
            }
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
            let Ok(has_quotes) = self.recorded().turn_has_quotes(&thread, turn) else {
                continue;
            };
            active.has_quotes = has_quotes;
            active.harness_command = held
                .harness_command
                .unwrap_or_else(|| crate::handoff::is_harness_slash_command(&active.message));
            active.from_person = held.from_person;
            active.scheduled_retry = held.scheduled_retry;
            active.folder = held.folder;
            active.wait_spec = held.wait_spec;
            active.reminder_handoff = held.reminder_handoff;
            active.desired_model = held.model.or_else(|| meta.model.clone());
            active.desired_effort = held.effort;
            active.effort_required = held.effort_required.unwrap_or(active.desired_effort.is_some());
            active.desired_switches = held.switches;
            let independent = (held.follow_up || held.parked_assignment.is_some())
                && matches!(self.recorded().task_parent(&thread), Ok(Some(parent)) if parent.independent);
            if held.handoff {
                active.task_context = Some(TaskContext::Handoff(held.parked_assignment.filter(|_| !independent)));
                active.handoff_pending = !active.harness_command;
            }
            if let Some(mut pending) = held.pending_move {
                active.existing_session_id = if pending.shared_resume {
                    pending.old_session_id.clone()
                } else {
                    None
                };
                pending.ready_session = None;
                pending.confirmed_access = None;
                active.move_commit = Some(pending);
            }
            if held.check_launch {
                active.launch = Some(Box::new(crate::service::turns::LaunchStart {
                    independent: false,
                    project_baseline: None,
                    instance: meta.harness_instance.clone(),
                    cwd: active.cwd.clone(),
                    session: held.first.then(|| crate::harness::LaunchSession {
                        mode: active.mode.clone(),
                        model: active.desired_model.clone().unwrap_or_default(),
                        effort: active.desired_effort.clone(),
                        configured_access: false,
                    }),
                    fingerprint: active.folder,
                    revision: self.project_revision(),
                }));
            }
            if held.follow_up && !independent {
                active.task_context = Some(TaskContext::FollowUp(held.parked_assignment));
            } else if self.recheck_after_pause(&thread) {
                active.pause_prompt(false);
            }
            active.user_images = message.images;
            active.user_documents = message.documents;
            active.delegate = message.delegate;
            let retired = reminders.as_ref().is_ok_and(|claims| {
                claims
                    .iter()
                    .any(|claim| claim.retired && claim.turn == turn && claim.owner.child.thread == thread)
            });
            if retired {
                if self
                    .restore_reminder_history(&thread, &mut active, &meta.harness_name)
                    .is_err()
                {
                    continue;
                }
            } else if !active.harness_command
                && let Some((kind, from)) = history_source(
                    meta.effective_handoff_kind(),
                    meta.handoff_from_harness.as_deref(),
                    active
                        .move_commit
                        .as_ref()
                        .map(|pending| (pending.shared_resume, pending.from_harness_name.as_str())),
                )
            {
                active.handoff_prompt =
                    self.render_handoff_for_turn(&thread, turn, &active.cwd, &meta.harness_name, kind, from);
                active.handoff_pending |= active.handoff_prompt.is_some();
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
        self.restore_reminders(reminders);
    }

    pub(in crate::service) fn answer_access(
        &mut self,
        thread: &str,
        turn: u64,
        request: &str,
        answer: &str,
        log: &mut Log,
    ) -> RequestOutcome {
        if let Err(message) = self.record().save_before_access_choice(thread) {
            return error_outcome(ErrorCode::StorageError, message);
        }
        let Some(active) = self
            .turns
            .working_prompt(thread, turn)
            .filter(|a| matches!(a.dispatch, TurnDispatch::ChoosingAccess) && a.stop_asked.is_none())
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
        if self.side_exceeds_parent(thread, mode) || !self.can_continue_turn(thread) {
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
        let behind_report = self.turns.harness_turn(thread).is_some();
        broadcasts.extend(self.stop_incompatible_delegates(thread, mode, log));
        broadcasts.extend(self.stop_images_on_mode_change(thread, mode, log));
        if let Some(active) = self.turns.working_prompt_mut(thread, turn) {
            if let Some(session) = active.launch.as_mut().and_then(|launch| launch.session.as_mut()) {
                mode.clone_into(&mut session.mode);
                session.configured_access = false;
            }
            if let Some(pending) = active.move_commit.as_mut().filter(|pending| !pending.committed) {
                pending.mode_changed_to = Some(mode.to_owned());
            }
            mode.clone_into(&mut active.mode);
            if crowbar_protocol::lever::AccessMode::parse(mode).is_some() {
                active.access = Some(format!("choose:{mode}"));
            }
            active.dispatch = if behind_report {
                TurnDispatch::WaitingForReport
            } else {
                TurnDispatch::WaitingForInit
            };
        }
        if behind_report {
            return RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts,
            };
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

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn a_held_harness_move_restores_history_only_for_a_fresh_session() {
        assert_eq!(
            history_source(None, None, Some((false, "Source"))),
            Some((HandoffKind::Harness, Some("Source")))
        );
        assert_eq!(
            history_source(Some(HandoffKind::Project), None, Some((false, "Source"))),
            Some((HandoffKind::ProjectAndHarness, Some("Source")))
        );
        assert_eq!(
            history_source(Some(HandoffKind::Tasks), None, Some((true, "Source"))),
            None
        );
    }
}
