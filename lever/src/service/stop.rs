//! The person's Stop of a thread, of one of its turns, or of every thread:
//! what the thread has on its way is withdrawn, what waits behind its turn
//! is dropped, and what works for it is asked to stop.

use super::Service;
use super::wire::{Broadcast, RequestOutcome, error_outcome, ok_reply};
use crate::log::Log;
use crowbar_protocol::lever::{ErrorCode, StoppedAll};

impl Service {
    pub(super) fn handle_stop_all(&mut self, log: &mut Log) -> RequestOutcome {
        let threads = self.threads_to_stop();
        let mut broadcasts = Vec::new();
        for tid in &threads {
            broadcasts.extend(self.stop_thread(tid, None, log));
        }
        // The global Stop holds every thread's waits, working or not (ADR 0058).
        broadcasts.extend(self.hold_waits_for_stop(None, log));
        RequestOutcome {
            reply: Some(StoppedAll { stopped: threads }.into()),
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
        // Skip SQLite lookup when the thread has live work so Stop succeeds even on DB error.
        if !self.has_work_to_stop(thread_id) {
            match self.recorded().meta(thread_id) {
                Ok(None) => return error_outcome(ErrorCode::NoThread, &format!("There is no thread {thread_id}.")),
                Err(err) => return error_outcome(ErrorCode::StorageError, &err),
                Ok(Some(_)) => {}
            }
        }

        let broadcasts = self.stop_thread(thread_id, requested_turn, log);
        RequestOutcome {
            reply: Some(ok_reply()),
            subscribe: None,
            broadcasts,
        }
    }

    fn stop_thread(&mut self, thread_id: &str, requested_turn: Option<u64>, log: &mut Log) -> Vec<Broadcast> {
        let mut broadcasts = self.withdraw_stopped_work(thread_id, requested_turn, log);
        broadcasts.extend(self.drop_queued(thread_id, None, log));
        broadcasts.extend(self.hold_waits_for_stop(Some(thread_id), log));
        broadcasts.extend(self.stop_turn(thread_id, requested_turn, log));
        broadcasts
    }
}
