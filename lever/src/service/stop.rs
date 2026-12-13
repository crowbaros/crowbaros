//! The person's Stop of a thread, of one of its turns, or of every thread:
//! what the thread has on its way is withdrawn, what waits behind its turn
//! is dropped, and what works for it is asked to stop.

use super::Service;
use super::wire::{Broadcast, RequestOutcome, error_outcome, error_reply, ok_reply};
use crate::log::Log;
use crowbar_protocol::lever::{ErrorCode, StoppedAll};

const STOP_UNSAVED: &str = "Lever asked the work to stop but could not save the Stop. It will try again.";

impl Service {
    pub(super) fn handle_stop_all(&mut self, log: &mut Log) -> RequestOutcome {
        let threads = self.threads_to_stop();
        let mut broadcasts = Vec::new();
        for tid in &threads {
            broadcasts.extend(self.stop_thread(tid, None, log));
        }
        broadcasts.extend(self.hold_waits_for_stop(None, log));
        let reply = if self.record().stop_tasks(None, None, Vec::new(), log) {
            StoppedAll { stopped: threads }.into()
        } else {
            error_reply(ErrorCode::StorageError, STOP_UNSAVED)
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn handle_stop(
        &mut self,
        thread_id: &str,
        requested_turn: Option<u64>,
        log: &mut Log,
    ) -> RequestOutcome {
        let mut current = self.recorded().working_turn_number(thread_id);
        let known = self.recorded().known_children(thread_id, requested_turn);
        if current.is_none() && (requested_turn.is_some() || (!self.has_work_to_stop(thread_id) && known.is_empty())) {
            match self.recorded().meta(thread_id) {
                Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
                Err(err) if !self.has_work_to_stop(thread_id) && known.is_empty() => {
                    return error_outcome(ErrorCode::StorageError, &err);
                }
                Ok(Some(meta)) => current = meta.latest_turn,
                Err(_) => current = requested_turn,
            }
        }
        if requested_turn.is_some() && requested_turn != current {
            let mut broadcasts = self.withdraw_stopped_work(thread_id, requested_turn, false, log);
            broadcasts.extend(self.stop_turn(thread_id, requested_turn, false, log));
            return RequestOutcome {
                reply: Some(ok_reply()),
                subscribe: None,
                broadcasts,
            };
        }
        let children = self
            .recorded()
            .attached_children(thread_id, requested_turn)
            .unwrap_or(known);
        let mut broadcasts = self.stop_attached(&children, log);
        broadcasts.extend(self.stop_thread(thread_id, requested_turn, log));
        let reply = if self.record().stop_tasks(Some(thread_id), requested_turn, children, log) {
            ok_reply()
        } else {
            error_reply(ErrorCode::StorageError, STOP_UNSAVED)
        };
        RequestOutcome {
            reply: Some(reply),
            subscribe: None,
            broadcasts,
        }
    }

    pub(super) fn stop_attached(&mut self, children: &[String], log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = Vec::new();
        for child in children {
            broadcasts.extend(self.stop_thread(child, None, log));
        }
        broadcasts
    }

    fn stop_thread(&mut self, thread_id: &str, requested_turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.withdraw_stopped_work(thread_id, requested_turn, true, log);
        broadcasts.extend(self.drop_queued(thread_id, None, log));
        broadcasts.extend(self.hold_waits_for_stop(Some(thread_id), log));
        broadcasts.extend(self.stop_turn(thread_id, requested_turn, true, log));
        broadcasts
    }
}
