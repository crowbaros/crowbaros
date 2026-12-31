mod application;
mod prepare;

use crate::log::Log;
use crate::service::Service;
use crate::service::action_worker::{COPY_UNAVAILABLE as UNAVAILABLE, CopyProgress, CopyStep, CopyWork};
use crate::service::decode::MainCaller;
use crate::service::turns::COPY_SAVE_FAILED as SAVE_FAILED;
use crate::service::wire::{Broadcast, RequestOutcome, mcp_result};
use crowbar_protocol::lever::{SystemCopyState as State, TaskSystemCopy};
use serde_json::Value;
use std::time::Instant;

const LOST: &str = "The system copy, its owner or the permission to use it changed. The operation stopped.";

fn reply(ok: bool, text: impl Into<String>) -> RequestOutcome {
    RequestOutcome {
        reply: Some(mcp_result(ok, text.into(), None)),
        ..RequestOutcome::default()
    }
}

impl Service {
    pub(super) fn call_in_system_copy(
        &mut self,
        child: &str,
        caller: Box<MainCaller>,
        peer: u64,
        tool: &str,
        arguments: &Value,
        log: &mut Log,
    ) -> RequestOutcome {
        let turn = caller.turn;
        if self.experiment_follow_up(child) {
            return reply(
                false,
                "The experiment ended. To use a system copy again, start a fresh assignment.",
            );
        }
        let Some(mut copy) = self.copy_assignment(child, turn).map(|assignment| assignment.copy) else {
            return reply(false, LOST);
        };
        if !self.verified_system_copy(child)
            || copy.id.is_none()
            || arguments.get("id").and_then(Value::as_str) != copy.id.as_deref()
        {
            return reply(false, "Use the ID of this assignment’s own system copy.");
        }
        if self.pending_actions().has_work_for_turn(child, turn) || self.has_root_ask(child) {
            return reply(false, "Wait for the current operation on this system copy to finish.");
        }
        if copy.state == State::Missing {
            return reply(
                false,
                "This assignment’s system copy is no longer available. Stop the experiment.",
            );
        }
        if matches!(copy.state, State::Interrupted | State::Partial | State::Applying) {
            return reply(
                false,
                "Check crowbar system-copy applied before doing more. The last application may be incomplete.",
            );
        }
        copy.selected.clear();
        self.clear_copy_selection(child);
        copy.state = match tool {
            "system_copy_run" => State::Running,
            "system_copy_changes" => State::Comparing,
            "system_copy_apply" => {
                let Some(digest) = application::select(&mut copy, arguments) else {
                    return reply(
                        false,
                        "Choose eligible files once each and give the digest from system_copy_changes.",
                    );
                };
                self.set_copy_selection(child, caller, digest);
                State::Selecting
            }
            _ => return reply(false, LOST),
        };
        let Ok(broadcasts) = self.save_copy(child, turn, &mut copy, log) else {
            return reply(false, SAVE_FAILED);
        };
        let step = CopyStep::Call {
            peer,
            since: Instant::now(),
        };
        if let Err(reason) = self.start_copy_step(child, turn, step, tool, arguments.clone(), log) {
            return reply(false, reason);
        }
        RequestOutcome {
            broadcasts,
            ..RequestOutcome::default()
        }
    }

    fn hold_copy_step(&mut self, mut work: CopyWork, copy: &TaskSystemCopy) {
        if let CopyProgress::Finished { ok: true, text } = &work.progress {
            match &work.step {
                CopyStep::Probe if prepare::command_state(text) == State::Ready => {
                    work.step = CopyStep::CheckOwner(copy.id.clone());
                    work.progress = CopyProgress::Start {
                        tool: "system_copy_list".into(),
                        arguments: serde_json::json!({}),
                    };
                }
                CopyStep::Recheck { .. } | CopyStep::Call { .. }
                    if matches!(copy.state, State::Checking | State::Selecting) =>
                {
                    work.progress = match self.selection_arguments(&work.thread, copy) {
                        Some(arguments) => CopyProgress::Start {
                            tool: "system_copy_apply".into(),
                            arguments,
                        },
                        None => CopyProgress::Finished {
                            ok: false,
                            text: LOST.into(),
                        },
                    };
                }
                _ => {}
            }
        }
        self.pending_actions().defer_copy(work);
    }

    pub(super) fn advance_system_copy(&mut self, work: CopyWork, log: &mut Log) -> RequestOutcome {
        let child = &work.thread;
        let turn = work.turn;
        if self.waits_to_start_again(child)
            || matches!(work.step, CopyStep::Recheck { .. }) && !self.has_root_ask(child)
        {
            return RequestOutcome::default();
        }
        let peer = work.step.peer();
        let recheck = matches!(work.step, CopyStep::Recheck { .. });
        let refused = |service: &mut Service, why: &'static str, log: &mut Log| {
            if peer.is_some() {
                return reply(false, why);
            }
            let mut outcome = RequestOutcome::default();
            if !recheck {
                outcome.broadcasts = service.fail_turn(child, turn, why, log);
            }
            outcome
        };
        let Some(assignment) = self.copy_assignment(child, turn) else {
            return refused(self, LOST, log);
        };
        let expired = crate::actions::copy_creation_timeout(work.retry_deadline());
        if assignment.waiting_for_parent && expired.is_none() {
            self.hold_copy_step(work, &assignment.copy);
            return RequestOutcome::default();
        }
        let mut copy = assignment.copy;
        let (ok, text) = match (work.progress, expired) {
            (CopyProgress::Start { .. }, Some(reason)) => (false, reason),
            (CopyProgress::Start { tool, arguments }, None) => {
                return match self.start_copy_step(child, turn, work.step, &tool, arguments, log) {
                    Ok(()) => RequestOutcome::default(),
                    Err(why) => refused(self, why, log),
                };
            }
            (CopyProgress::Finished { ok, text }, _) => (ok, text),
        };
        let step = work.step;
        let mut outcome = RequestOutcome::default();
        match step {
            CopyStep::Call { peer, since } => {
                if ok && copy.state == State::Selecting {
                    return self.ask_to_apply(child, turn, (peer, since), &mut copy, &text, log);
                }
                if !ok && text.starts_with("invalid-input:") {
                    let step = CopyStep::InspectAfterError {
                        peer,
                        error: text.clone(),
                    };
                    if self
                        .start_copy_step(child, turn, step, "system_copy_list", serde_json::json!({}), log)
                        .is_ok()
                    {
                        return outcome;
                    }
                }
                copy.state = match (ok, copy.state) {
                    (false, _) if text.starts_with("permission-denied:") => State::Missing,
                    (false, State::Selecting) if text.starts_with("conflict:") => State::Stale,
                    (true, State::Running) => prepare::command_state(&text),
                    (true, State::Comparing) => State::Ready,
                    _ => State::Failed,
                };
                outcome = reply(ok, text);
            }
            CopyStep::InspectAfterError { error, .. } => {
                copy.state =
                    if ok && prepare::owned(&text, child, copy.id.as_deref()) == Some(prepare::Ownership::Missing) {
                        State::Missing
                    } else {
                        State::Failed
                    };
                outcome = reply(false, error);
            }
            CopyStep::Recheck { expected, answer } => {
                if copy.state != State::Checking || !self.has_root_ask(child) {
                    return outcome;
                }
                let current = ok
                    && self.selection_for(child).is_some()
                    && application::prepared(&copy, &text).as_ref() == Some(&expected);
                copy.state = if current {
                    State::Applying
                } else if !ok && (text.starts_with("invalid-input:") || text.starts_with("permission-denied:")) {
                    State::Missing
                } else {
                    State::Stale
                };
                if !current {
                    copy.pending_record = None;
                }
                if let Ok(events) = self.save_copy(child, turn, &mut copy, log) {
                    outcome.broadcasts = events;
                    let _ = answer.send(current);
                }
                return outcome;
            }
            _ => {
                outcome.broadcasts =
                    self.after_copy_setup(child, turn, step, &mut copy, if ok { Ok(text) } else { Err(text) }, log);
                return outcome;
            }
        }
        let Ok(events) = self.save_copy(child, turn, &mut copy, log) else {
            return reply(false, SAVE_FAILED);
        };
        outcome.broadcasts = events;
        outcome
    }
}
