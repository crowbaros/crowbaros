//! What follows a harness process that is gone, whether Lever ended it or it
//! ended on its own: what its thread had on the way is withdrawn, what the
//! harness had yet to take waits again, and its subagents and its turn end.

use super::wire::Effects;
use super::{HarnessKey, Service};
use crate::log::Log;

pub(super) enum ProcessEnd {
    Stop,
    Archive,
    ArchiveProject,
    Delete,
}

impl Service {
    /// Ends a harness with every process under it, and what was under way
    /// with it.
    pub(super) fn kill_harness_slot(&mut self, key: &HarnessKey, why: &str, log: &mut Log) -> Effects {
        let instance_id = self.kill_slot(key, why, log);
        self.after_harness_gone_for(key, instance_id.as_deref(), "The harness was stopped.", false, log)
    }

    /// Ends every process of a thread, and what was under way with its
    /// harness when it had one.
    pub(super) fn end_thread_processes(&mut self, thread_id: &str, end: ProcessEnd, log: &mut Log) -> Effects {
        let (reason, message) = match end {
            ProcessEnd::Stop => ("on Stop", "The harness was stopped."),
            ProcessEnd::Archive => ("on thread archive", "This thread was archived."),
            ProcessEnd::ArchiveProject => ("on project archive", "This project was archived."),
            ProcessEnd::Delete => ("on thread delete", "This thread was deleted."),
        };
        match self.end_thread_slot(thread_id, reason, log) {
            Some(instance_id) => self.after_harness_gone_for(
                &HarnessKey::Thread(thread_id.to_string()),
                Some(&instance_id),
                message,
                false,
                log,
            ),
            None if self.waits_to_start_again(thread_id) => Effects {
                broadcasts: self.interrupt_thread(thread_id, log),
                replies: Vec::new(),
            },
            None => Effects::default(),
        }
    }

    /// A harness exited on its own: what is left under it ends, and so does
    /// what was under way with it.
    /// What the harness wrote outside its protocol is shown in its thread,
    /// and Lever's log has only how much.
    pub(super) fn on_harness_exited_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        if let Some(tid) = key.thread_id()
            && self.can_recover_background_archive_hold(tid)
            && let Some((instance_id, config)) = self.take_background_archive_hold(tid)
        {
            let folder = self.take_starting_session_folder(tid);
            let stopped_instance = self.reap_exited_slot(key, log).instance;
            let replies = self.forget_gone_slot_for_background_archive_recovery(
                key,
                stopped_instance.as_deref(),
                "The harness exited unexpectedly.",
            );
            if let Some(folder) = folder {
                self.note_starting_session_folder(tid, Some(folder));
            }
            self.hold_start(tid, instance_id, config);
            return Effects {
                broadcasts: Vec::new(),
                replies,
            };
        }
        let super::slots::Reaped {
            instance: instance_id,
            off_protocol,
            by_itself,
        } = self.reap_exited_slot(key, log);
        let said = match (key.thread_id(), off_protocol) {
            (Some(tid), Some(said)) => self.note_harness_exit(tid, &said.tail, log),
            _ => Vec::new(),
        };
        let mut effects = self.after_harness_gone_for(
            key,
            instance_id.as_deref(),
            "The harness exited unexpectedly.",
            by_itself,
            log,
        );
        effects.broadcasts.splice(0..0, said);
        effects
    }

    fn after_harness_gone_for(
        &mut self,
        key: &HarnessKey,
        instance_id: Option<&str>,
        why: &str,
        by_itself: bool,
        log: &mut Log,
    ) -> Effects {
        let mut replies = self.forget_gone_slot(key, instance_id, why);
        let Some(tid) = key.thread_id() else {
            return Effects {
                broadcasts: Vec::new(),
                replies,
            };
        };

        let choosing = self
            .turns
            .working_turn(tid)
            .is_some_and(|a| matches!(a.dispatch, super::turns::TurnDispatch::ChoosingAccess));
        let mut broadcasts = self.withdraw_requests(
            |w| w.thread_id == tid && w.target != super::turns::RequestTarget::Access,
            log,
        );
        broadcasts.extend(self.withdraw_waiting_shares(|w| w.thread_id == tid, why));
        self.cancel_terminal_reads(|r| r.thread_id == tid, why, true);
        broadcasts.extend(self.cancel_waits(|t, _, _| t == tid, why, true));
        self.cancel_thread_captures(tid, why);
        broadcasts.extend(self.stop_thread_images(tid, "The Harness stopped."));
        replies.extend(self.drain_peer_replies());

        let untaken = self.settle_unanswered_steers(tid, log);
        replies.extend(untaken.replies);
        broadcasts.extend(untaken.broadcasts);

        if !choosing && !self.waits_to_start_again(tid) {
            let starts = by_itself.then(|| self.exited_before_prompt(tid, why, log)).flatten();
            broadcasts.extend(starts.unwrap_or_else(|| self.interrupt_thread(tid, log)));
        }

        Effects { broadcasts, replies }
    }

    /// A thread's harness did not end a turn it was asked to stop. The turn
    /// ends as stopped, and that thread's harness ends with every process in
    /// its group, leaving other threads running.
    pub(super) fn force_stop(&mut self, thread_id: &str, turn: u64, log: &mut Log) -> Effects {
        let mut effects = Effects {
            broadcasts: self.end_turn_as_stopped(thread_id, turn, log),
            replies: Vec::new(),
        };
        effects.extend(self.kill_harness_slot(
            &HarnessKey::Thread(thread_id.to_string()),
            "it did not stop a turn when asked",
            log,
        ));
        effects
    }
}
