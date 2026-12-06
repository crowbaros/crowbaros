//! Thread archive and delete lifecycle handlers.

use super::turns::{DeleteTarget, PendingDelete};
use super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, error_outcome, refusal_about, store_failed, unix_now,
};
use super::{HarnessKey, Service, session_owned_by_other_in};
use crate::log::{Event, Log};
use serde_json::{Value, json};
use std::collections::VecDeque;
use std::path::PathBuf;

/// Whether a thread ID names a directory of its own and nothing else: no
/// separator, no `.` or `..`, nothing hidden, nothing that is not printable.
fn is_plain_name(thread: &str) -> bool {
    !thread.is_empty()
        && thread.len() <= 128
        && !thread.starts_with('.')
        && thread
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

impl Service {
    pub(super) fn handle_lifecycle(&mut self, peer_id: u64, op: &str, value: &Value, log: &mut Log) -> RequestOutcome {
        let Some(thread) = value.get("thread").and_then(Value::as_str).filter(|s| !s.is_empty()) else {
            return error_outcome("invalid-request", "Expected a non-empty thread ID.");
        };
        let meta = match self.store.thread_meta(thread) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome("no-thread", "This thread no longer exists."),
            Err(e) => return error_outcome("storage-error", &e),
        };
        if self.turns.deleting(thread) {
            return error_outcome("working", "This thread is being deleted.");
        }
        if op == "archive" {
            let archived = match value.get("archived") {
                None => true,
                Some(Value::Bool(b)) => *b,
                _ => return error_outcome("invalid-request", "Expected archived to be a boolean."),
            };
            if let Err(e) = self.store.archive_thread(thread, archived) {
                return error_outcome("storage-error", &e);
            }
            self.flush_pending_session_reset(thread);
            let mut broadcasts = Vec::new();
            if archived {
                for pending in &mut self.turns.pending_steers {
                    if pending.thread_id == thread {
                        pending.stopped = true;
                    }
                }
                broadcasts.extend(self.drop_queued(thread, None, log));
                // A title being written for it is no longer wanted.
                broadcasts.extend(self.end_title_runs_for(thread, log));
                broadcasts.extend(self.withdraw_waiting_shares(|w| w.thread_id == thread, "This thread was archived."));
                self.cancel_terminal_reads(|r| r.thread_id == thread, "This thread was archived.", true);
                broadcasts.extend(self.cancel_waits(|t, _, _| t == thread, "This thread was archived.", true));
                self.waits.drop_thread(thread);
                broadcasts.extend(self.end_thread_waits(thread, log));
                self.withdraw_root_asks(thread, "This thread was archived.", log);
                let cancelled_actions = self.pending_actions.cancel_thread(thread, "This thread was archived.");
                self.pending_peer_replies.extend(cancelled_actions);
                self.captures.cancel_for_thread(thread, "This thread was archived.");
                self.cleanup_thread_shares(thread);
                // Archiving a thread ends its harness (if running) and every
                // process in its control group / process group (ADR 0050).
                let ended = self.end_thread_processes(thread, "on thread archive", log);
                broadcasts.extend(ended.broadcasts);
                self.pending_peer_replies.extend(ended.replies);
            }
            broadcasts.push(Broadcast {
                thread_id: thread.into(),
                message: json!({"event":"archived", "thread":thread, "archived":archived}),
            });
            return RequestOutcome {
                reply: Some(json!({"reply":"archived", "thread":thread, "archived":archived})),
                subscribe: None,
                broadcasts,
            };
        }
        self.save_endings();
        if self.thread_busy(thread)
            || self.turns.has_working_subagent(thread)
            || self.turns.has_waiting_request(thread)
            || self.terminal_reads.has_work_for_thread(thread)
            || self.captures.has_work_for_thread(thread)
            || self.waits.has_work_for_thread(thread)
            || self.pending_actions.has_work_for_thread(thread)
            || self.turns.has_pending_steer(thread)
            || meta.working_turn.is_some()
            || self.journal.has_unsaved_for_thread(thread)
            || self.catalog.has_pending_set_model(thread)
        {
            return error_outcome(
                "working",
                "Stop this thread and wait for it to finish before deleting it.",
            );
        }
        // Delete retired (pre-move) sessions first, then the thread's current
        // session last, skipping any session ID currently owned by another live
        // thread in the harness. Each succeeded delete is persisted in
        // `finish_delete` so a partial failure never retries an already-deleted
        // session.
        let instance_id = self.resolve_thread_instance(&meta);
        let scope_instance = instance_id.as_deref().unwrap_or(crate::settings::OPENCODE_INSTANCE_ID);
        let mut sessions: VecDeque<DeleteTarget> = VecDeque::new();
        match self.store.retired_sessions_for_thread(thread) {
            Ok(retired) => {
                for sid in retired {
                    let owned_by_other = self.session_owned_by_other(scope_instance, thread, &sid);
                    if !owned_by_other && !sessions.iter().any(|t| t.session_id == sid) {
                        sessions.push_back(DeleteTarget {
                            session_id: sid,
                            retired: true,
                        });
                    }
                }
            }
            Err(e) => {
                store_failed(log, &e);
                return error_outcome("storage-error", &e);
            }
        }
        if let Some(session) = meta.harness_session_id.as_deref().filter(|s| !s.is_empty()) {
            let owned_by_other = self.session_owned_by_other(scope_instance, thread, session);
            if !owned_by_other && !sessions.iter().any(|t| t.session_id == session) {
                sessions.push_back(DeleteTarget {
                    session_id: session.to_string(),
                    retired: false,
                });
            }
        }
        // The delete goes ahead from here. A title being written for the
        // thread is no longer wanted, whether its record goes now or once
        // its harness has deleted its session.
        let ended_titles = self.end_title_runs_for(thread, log);
        let mut outcome =
            self.delete_sessions_then_record(peer_id, thread, &meta, instance_id.as_deref(), sessions, log);
        // That its title is no longer being written is said before that the
        // thread is gone.
        let said = std::mem::replace(&mut outcome.broadcasts, ended_titles);
        outcome.broadcasts.extend(said);
        outcome
    }

    /// Asks the thread's harness to delete its sessions, where it can, and
    /// then deletes the thread's record.
    fn delete_sessions_then_record(
        &mut self,
        peer_id: u64,
        thread: &str,
        meta: &crate::store::ThreadMeta,
        instance_id: Option<&str>,
        sessions: VecDeque<DeleteTarget>,
        log: &mut Log,
    ) -> RequestOutcome {
        if !sessions.is_empty() {
            let runnable = instance_id.filter(|id| {
                self.resolve_runnable_instance(id, true, meta.harness_name.as_deref())
                    .is_ok()
            });
            if let Some(inst_id) = runnable {
                let thread_key = HarnessKey::Thread(thread.to_string());
                let harness_key = if self.harnesses.contains_key(&thread_key) {
                    thread_key
                } else {
                    HarnessKey::Probe(inst_id.to_string())
                };
                if let Err(e) = self.ensure_harness(harness_key.clone(), inst_id, log) {
                    return error_outcome("harness-error", &e);
                }
                self.turns.pending_deletes.push(PendingDelete {
                    peer_id,
                    thread: thread.into(),
                    harness_key: harness_key.clone(),
                    remaining: sessions,
                    in_flight: None,
                    warning: None,
                });
                let effects = self.dispatch_deletes_for(&harness_key, log);
                // An unsupported deletion finishes synchronously; otherwise the peer waits.
                return RequestOutcome {
                    reply: effects.replies.into_iter().next().map(|r| r.message),
                    subscribe: None,
                    broadcasts: effects.broadcasts,
                };
            }
            return self.delete_record(
                thread,
                Some("This thread's harness is off or removed; its session copy may remain."),
                log,
            );
        }
        self.delete_record(thread, None, log)
    }

    fn delete_record(&mut self, thread: &str, warning: Option<&str>, log: &mut Log) -> RequestOutcome {
        let ended_waits = self.end_thread_waits(thread, log);
        if let Err(e) = self.store.delete_thread(thread, unix_now()) {
            let mut outcome = error_outcome("storage-error", &e);
            outcome.broadcasts = ended_waits;
            return outcome;
        }
        self.turns.subagent_threads.remove(thread);
        self.turns.held_stops.remove(thread);
        self.turns.drain_wanted.remove(thread);
        self.turns.pending_session_resets.remove(thread);
        self.turns.purge_desktop_context(thread);
        self.waits.drop_thread(thread);
        self.withdraw_root_asks(thread, "This thread was deleted.", log);
        let cancelled_actions = self.pending_actions.cancel_thread(thread, "This thread was deleted.");
        self.pending_peer_replies.extend(cancelled_actions);
        self.cleanup_thread_shares(thread);
        self.mcp.forget_thread(thread);
        if let Some(h) = self.thread_harness_mut(thread) {
            h.forget_session(thread);
        }
        // Ending a thread ends its harness (if still running) and every
        // process in its control group / process group (ADR 0050).
        let ended = self.end_thread_processes(thread, "on thread delete", log);
        self.pending_peer_replies.extend(ended.replies);
        self.remove_thread_files(thread, log);
        self.catalog.thread_commands.remove(thread);
        let mut broadcasts = ended_waits;
        broadcasts.extend(ended.broadcasts);
        broadcasts.push(Broadcast {
            thread_id: thread.into(),
            message: json!({"event":"deleted", "thread":thread}),
        });
        RequestOutcome {
            reply: Some(json!({"reply":"deleted", "thread":thread, "warning":warning})),
            subscribe: None,
            broadcasts,
        }
    }

    /// Sets where each thread's own files are kept (`--thread-files`).
    pub fn set_thread_files(&mut self, dir: PathBuf) {
        self.thread_files = Some(dir);
    }

    /// Removes a deleted thread's own files, such as its Chromium's profile
    /// (ADR 0061), once its processes have ended. A thread ID that is not a
    /// plain name is never joined to the path.
    fn remove_thread_files(&mut self, thread: &str, log: &mut Log) {
        let Some(dir) = self.thread_files.as_ref() else {
            return;
        };
        if !is_plain_name(thread) {
            return;
        }
        let path = dir.join(thread);
        match std::fs::remove_dir_all(&path) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => {
                let _ = log.write(
                    Event::Error,
                    &format!("could not remove {}'s files at {}: {e}", thread, path.display()),
                );
            }
        }
    }

    pub(super) fn finish_delete(
        &mut self,
        thread: &str,
        result: Result<(), String>,
        warning: Option<&str>,
        log: &mut Log,
    ) -> Effects {
        let Some(i) = self.turns.pending_deletes.iter().position(|p| p.thread == thread) else {
            return Effects::default();
        };
        let harness_key = self.turns.pending_deletes[i].harness_key.clone();
        if result.is_ok() && warning.is_none() {
            if let Some(deleted) = self.turns.pending_deletes[i].in_flight.take()
                && let Err(err) = self.store.mark_session_deleted(thread, &deleted.session_id, unix_now())
            {
                store_failed(log, &err);
                let pending = self.turns.pending_deletes.remove(i);
                let outcome = error_outcome("storage-error", &err);
                self.refresh_idle_timers();
                return Effects {
                    broadcasts: outcome.broadcasts,
                    replies: vec![PeerReply {
                        peer_id: pending.peer_id,
                        message: refusal_about(outcome.reply.unwrap(), thread),
                        subscribe: None,
                    }],
                };
            }
            if !self.turns.pending_deletes[i].remaining.is_empty() {
                return self.dispatch_deletes_for(&harness_key, log);
            }
        } else if result.is_err()
            && self.turns.pending_deletes[i]
                .in_flight
                .as_ref()
                .is_some_and(|t| t.retired)
        {
            // A retired pre-move session that the harness cannot delete (for
            // instance already removed) warns rather than making the thread
            // impossible to delete. Leave its retirement row intact until
            // `delete_record` commits so if deleting the current session also
            // fails, a retry tries this session again and preserves the warning.
            let _ = self.turns.pending_deletes[i].in_flight.take();
            let _ = log.write(Event::Error, "could not delete a retired harness session");
            self.turns.pending_deletes[i].warning =
                Some("Could not delete an earlier session on the harness; its copy may remain.".to_string());
            if !self.turns.pending_deletes[i].remaining.is_empty() {
                return self.dispatch_deletes_for(&harness_key, log);
            }
            let pending = self.turns.pending_deletes.remove(i);
            let outcome = self.delete_record(thread, pending.warning.as_deref(), log);
            self.refresh_idle_timers();
            return Effects {
                broadcasts: outcome.broadcasts,
                replies: vec![PeerReply {
                    peer_id: pending.peer_id,
                    message: refusal_about(outcome.reply.unwrap(), thread),
                    subscribe: None,
                }],
            };
        }
        let pending = self.turns.pending_deletes.remove(i);
        let combined_warning = warning.or(pending.warning.as_deref());
        let outcome = match result {
            Ok(()) => self.delete_record(thread, combined_warning, log),
            Err(e) => error_outcome("harness-error", &e),
        };
        self.refresh_idle_timers();
        Effects {
            broadcasts: outcome.broadcasts,
            replies: vec![PeerReply {
                peer_id: pending.peer_id,
                message: refusal_about(outcome.reply.unwrap(), thread),
                subscribe: None,
            }],
        }
    }

    pub(super) fn dispatch_deletes_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let mut unsupported = Vec::new();
        let mut finished = Vec::new();
        let ready = self.harnesses.get(key).is_some_and(|s| s.harness.is_initialized());
        let slot_instance = self
            .harnesses
            .get(key)
            .map(|s| s.instance_id.clone())
            .unwrap_or_else(|| crate::settings::OPENCODE_INSTANCE_ID.to_string());
        if ready {
            let mut to_send: Vec<(usize, String, String)> = Vec::new();
            for (idx, pending) in self.turns.pending_deletes.iter_mut().enumerate() {
                if pending.harness_key != *key || pending.in_flight.is_some() {
                    continue;
                }
                let mut dispatched = false;
                while let Some(target) = pending.remaining.pop_front() {
                    // Never delete a session ID that another thread in the same instance now owns.
                    if session_owned_by_other_in(&self.harnesses, &slot_instance, &pending.thread, &target.session_id) {
                        continue;
                    }
                    let sid = target.session_id.clone();
                    pending.in_flight = Some(target);
                    to_send.push((idx, pending.thread.clone(), sid));
                    dispatched = true;
                    break;
                }
                if !dispatched && pending.remaining.is_empty() {
                    finished.push(pending.thread.clone());
                }
            }
            for (idx, thread, sid) in to_send {
                let sent = self
                    .harnesses
                    .get_mut(key)
                    .is_some_and(|s| s.harness.delete_session(&thread, &sid));
                if !sent {
                    if let Some(pending) = self.turns.pending_deletes.get_mut(idx) {
                        pending.in_flight = None;
                    }
                    unsupported.push(thread);
                }
            }
        }
        let mut effects = Effects::default();
        for thread in unsupported {
            effects.extend(self.finish_delete(
                &thread,
                Ok(()),
                Some("The harness does not support session deletion; its copy may remain."),
                log,
            ));
        }
        for thread in finished {
            effects.extend(self.finish_delete(&thread, Ok(()), None, log));
        }
        effects
    }
}

#[cfg(test)]
mod tests {
    use super::is_plain_name;

    #[test]
    fn only_a_plain_thread_id_names_a_directory() {
        for id in ["t-0123456789ab", "t_1", "thread.2"] {
            assert!(is_plain_name(id), "{id}");
        }
        for id in [
            "",
            ".",
            "..",
            ".hidden",
            "a/b",
            "../t-1",
            "t 1",
            "t\n1",
            &"t".repeat(129),
        ] {
            assert!(!is_plain_name(id), "{id:?}");
        }
    }
}
