use super::subagents::SubagentUpdate;
use super::wire::{Effects, RequestOutcome, error_outcome, ok_reply};
use super::{HarnessKey, Service};
use crate::log::Log;
use crowbar_protocol::lever::{ErrorCode, SubagentControls};
use std::time::{Duration, Instant};

pub(super) struct SubagentSteer {
    peer: u64,
    pub(super) thread: String,
    turn: u64,
    id: String,
    text: String,
    pub(super) deadline: Instant,
}

fn uncertain() -> RequestOutcome {
    error_outcome(
        ErrorCode::Refused,
        "The harness didn’t confirm delivery. Check the subagent’s work before sending again.",
    )
}

impl Service {
    pub(super) fn live_subagent_controls(&self, thread: &str, id: &str) -> Option<SubagentControls> {
        let sub = self.recorded().working_subagent(id)?;
        if sub.thread_id != thread
            || sub.stop_asked.is_some()
            || self.recorded().being_deleted(thread)
            || self.recorded().launch_pending(thread, id)
        {
            return None;
        }
        self.thread_harness(thread)?.subagent_controls(&sub.harness_session_id)
    }

    fn subagent_target(&self, thread: &str, id: &str, run: u64, steer: bool) -> Option<(String, u64)> {
        let controls = self.live_subagent_controls(thread, id)?;
        if controls.run != run || controls.stopping || !(if steer { controls.steer } else { controls.stop }) {
            return None;
        }
        let sub = self.recorded().working_subagent(id)?;
        Some((sub.harness_session_id.clone(), sub.turn))
    }

    pub(super) fn stop_one_subagent(&mut self, thread: &str, id: &str, run: u64, log: &mut Log) -> RequestOutcome {
        let Some((session, _)) = self.subagent_target(thread, id, run, false).filter(|(session, _)| {
            self.thread_harness_mut(thread)
                .is_some_and(|h| h.stop_subagent(session))
        }) else {
            return error_outcome(
                ErrorCode::Refused,
                "This subagent can’t be stopped individually in its current run.",
            );
        };
        self.stop_helper_commands(thread, id, Instant::now());
        let mut effects = self.handle_subagent_updated(
            thread,
            &session,
            SubagentUpdate {
                title: None,
                state: None,
                error: None,
                launch: None,
            },
            log,
        );
        effects.broadcasts.extend(self.withdraw_requests(
            |w| w.thread_id == thread && w.record.subagent.as_deref() == Some(id),
            log,
        ));
        effects.broadcasts.extend(self.stop_subagent_images(thread, id));
        RequestOutcome {
            reply: Some(ok_reply()),
            broadcasts: effects.broadcasts,
            ..Default::default()
        }
    }

    pub(super) fn steer_one_subagent(
        &mut self,
        peer: u64,
        thread: &str,
        id: &str,
        run: u64,
        text: String,
    ) -> RequestOutcome {
        let Some((session, turn)) = self.subagent_target(thread, id, run, true) else {
            return error_outcome(
                ErrorCode::Refused,
                "This subagent can’t take a message in its current run.",
            );
        };
        if self.turns.subagent_steers.values().any(|pending| pending.id == id) {
            return error_outcome(ErrorCode::Refused, "Wait for this subagent to take the last message.");
        }
        let steer = self.turns.next_steer_number();
        if !self
            .thread_harness_mut(thread)
            .is_some_and(|h| h.steer_subagent(&session, steer, &text))
        {
            return error_outcome(
                ErrorCode::Refused,
                "The harness couldn’t send this message to the subagent.",
            );
        }
        self.turns.subagent_steers.insert(
            steer,
            SubagentSteer {
                peer,
                thread: thread.into(),
                turn,
                id: id.into(),
                text,
                deadline: Instant::now() + Duration::from_secs(10),
            },
        );
        RequestOutcome::default()
    }

    pub(super) fn subagent_steer_answered(
        &mut self,
        key: &HarnessKey,
        steer: u64,
        taken: Option<bool>,
        log: &mut Log,
    ) -> Option<Effects> {
        let pending = self.turns.subagent_steers.get(&steer)?;
        if key.thread_id() != Some(pending.thread.as_str()) {
            return Some(Effects::default());
        }
        let SubagentSteer {
            peer,
            thread,
            turn,
            id,
            text,
            ..
        } = self.turns.subagent_steers.remove(&steer)?;
        let mut effects = Effects::default();
        let outcome = match taken {
            Some(true) => {
                effects
                    .broadcasts
                    .extend(self.record().flush_subagent_text(&thread, turn, &id, None, log));
                let saved = self
                    .record()
                    .subagent_text(&thread, turn, &id, ("person", &text, true), log);
                if let Some(message) = saved {
                    effects.broadcasts.push(message);
                    effects
                        .broadcasts
                        .extend(self.record().flush_subagent_text(&thread, turn, &id, None, log));
                    RequestOutcome {
                        reply: Some(ok_reply()),
                        ..Default::default()
                    }
                } else {
                    error_outcome(
                        ErrorCode::StorageError,
                        "The subagent took the message, but Lever couldn’t save it.",
                    )
                }
            }
            Some(false) => error_outcome(ErrorCode::Refused, "The subagent didn’t take the message."),
            None => uncertain(),
        };
        effects.push_outcome(Some(peer), outcome);
        Some(effects)
    }

    pub(super) fn unconfirmed_subagent_steers(&mut self, due: impl Fn(&SubagentSteer) -> bool) -> Effects {
        let mut effects = Effects::default();
        self.turns.subagent_steers.retain(|_, pending| {
            if !due(pending) {
                return true;
            }
            effects.push_outcome(Some(pending.peer), uncertain());
            false
        });
        effects
    }
}
