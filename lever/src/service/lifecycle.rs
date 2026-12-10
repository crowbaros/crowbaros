//! Thread archive and delete lifecycle handlers.

use super::decode::ThreadEnd;
use super::turns::{DeleteTarget, PendingDelete};
use super::wire::{
    Broadcast, Effects, PeerReply, RequestOutcome, error_outcome, error_reply, refusal_about, store_failed,
};
use super::{HarnessKey, Service};
use crate::log::{Event, Log};
use crowbar_protocol::lever::{ErrorCode, Event as WireEvent, Reply as WireReply};
use serde_json::Value;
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
    pub(super) fn handle_lifecycle(
        &mut self,
        peer_id: u64,
        thread: &str,
        end: ThreadEnd<'_>,
        log: &mut Log,
    ) -> RequestOutcome {
        let meta = match self.recorded().meta(thread) {
            Ok(Some(meta)) => meta,
            Ok(None) => return error_outcome(ErrorCode::NoThread, "This thread no longer exists."),
            Err(e) => return error_outcome(ErrorCode::StorageError, &e),
        };
        if self.turns.deleting(thread) {
            return error_outcome(ErrorCode::Working, "This thread is being deleted.");
        }
        if let ThreadEnd::Archive { archived } = end {
            let archived = match archived {
                None => true,
                Some(Value::Bool(b)) => *b,
                _ => return error_outcome(ErrorCode::InvalidRequest, "Expected archived to be a boolean."),
            };
            if let Err(e) = self.record().archive(thread, archived) {
                return error_outcome(ErrorCode::StorageError, &e);
            }
            self.flush_pending_session_reset(thread);
            let mut broadcasts = Vec::new();
            if archived {
                self.turns.stop_pending_steers(thread);
                broadcasts.extend(self.drop_queued(thread, None, log));
                broadcasts.extend(self.end_title_runs_for(thread, log));
                broadcasts.extend(self.withdraw_waiting_shares(|w| w.thread_id == thread, "This thread was archived."));
                self.cancel_terminal_reads(|r| r.thread_id == thread, "This thread was archived.", true);
                broadcasts.extend(self.cancel_waits(|t, _, _| t == thread, "This thread was archived.", true));
                self.waits.drop_thread(thread);
                broadcasts.extend(self.end_thread_waits(thread, log));
                self.withdraw_root_asks(thread, "This thread was archived.", log);
                let cancelled_actions = self.pending_actions.cancel_thread(thread, "This thread was archived.");
                self.reply_later_all(cancelled_actions);
                self.cancel_thread_captures(thread, "This thread was archived.");
                self.cleanup_thread_shares(thread);
                // End the harness and every process in the thread's cgroup/process group (ADR 0050).
                let ended = self.end_thread_processes(thread, "on thread archive", log);
                broadcasts.extend(ended.broadcasts);
                self.reply_later_all(ended.replies);
            }
            broadcasts.push(Broadcast {
                thread_id: thread.into(),
                message: WireEvent::Archived {
                    thread: thread.to_string(),
                    archived,
                }
                .into(),
            });
            return RequestOutcome {
                reply: Some(
                    WireReply::Archived {
                        thread: thread.to_string(),
                        archived,
                    }
                    .into(),
                ),
                subscribe: None,
                broadcasts,
            };
        }
        self.record().save_endings();
        if self.thread_busy(thread)
            || self.turns.has_working_subagent(thread)
            || self.turns.has_waiting_request(thread)
            || self.terminal_reads.has_work_for_thread(thread)
            || self.captures.has_work_for_thread(thread)
            || self.waits.has_work_for_thread(thread)
            || self.pending_actions.has_work_for_thread(thread)
            || self.turns.has_pending_steer(thread)
            || meta.working_turn.is_some()
            || self.recorded().end_unsaved(thread)
            || self.set_model_pending(thread)
        {
            return error_outcome(
                ErrorCode::Working,
                "Stop this thread and wait for it to finish before deleting it.",
            );
        }
        // Queue retired sessions before the current session (skipping ones owned elsewhere); finish_delete checkpoints each.
        let instance_id = self.resolve_thread_instance(&meta);
        let scope_instance = instance_id.as_deref().unwrap_or(crate::settings::OPENCODE_INSTANCE_ID);
        let mut sessions: VecDeque<DeleteTarget> = VecDeque::new();
        match self.recorded().retired_sessions(thread) {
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
                return error_outcome(ErrorCode::StorageError, &e);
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
        let ended_titles = self.end_title_runs_for(thread, log);
        let mut outcome =
            self.delete_sessions_then_record(peer_id, thread, &meta, instance_id.as_deref(), sessions, log);
        // Emit title-run-ended broadcasts before thread-deleted.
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
                let harness_key = if self.harnesses.holds(&thread_key) {
                    thread_key
                } else {
                    HarnessKey::Probe(inst_id.to_string())
                };
                if let Err(e) = self.ensure_harness(harness_key.clone(), inst_id, log) {
                    return error_outcome(ErrorCode::HarnessError, &e);
                }
                self.turns.push_pending_delete(PendingDelete {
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
        if let Err(e) = self.record().thread_deleted(thread) {
            let mut outcome = error_outcome(ErrorCode::StorageError, &e);
            outcome.broadcasts = ended_waits;
            return outcome;
        }
        self.waits.drop_thread(thread);
        self.withdraw_root_asks(thread, "This thread was deleted.", log);
        let cancelled_actions = self.pending_actions.cancel_thread(thread, "This thread was deleted.");
        self.reply_later_all(cancelled_actions);
        self.cleanup_thread_shares(thread);
        self.mcp.forget_thread(thread);
        if let Some(h) = self.thread_harness_mut(thread) {
            h.forget_session(thread);
        }
        // End the harness and every process in the thread's cgroup/process group (ADR 0050).
        let ended = self.end_thread_processes(thread, "on thread delete", log);
        self.reply_later_all(ended.replies);
        self.remove_thread_files(thread, log);
        if let Some(att_dir) = self.recorded().attachments_dir(thread) {
            match std::fs::remove_dir_all(&att_dir) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => {
                    let _ = log.write(
                        Event::Error,
                        &format!(
                            "could not remove {}'s attachments at {}: {e}",
                            thread,
                            att_dir.display()
                        ),
                    );
                }
            }
        }
        self.forget_thread_commands(thread);
        let mut broadcasts = ended_waits;
        broadcasts.extend(ended.broadcasts);
        broadcasts.push(Broadcast {
            thread_id: thread.into(),
            message: WireEvent::Deleted {
                thread: thread.to_string(),
            }
            .into(),
        });
        RequestOutcome {
            reply: Some(
                WireReply::Deleted {
                    thread: thread.to_string(),
                    warning: warning.map(str::to_string),
                }
                .into(),
            ),
            subscribe: None,
            broadcasts,
        }
    }

    /// Sets where each thread's own files are kept (`--thread-files`).
    pub fn set_thread_files(&mut self, dir: PathBuf) {
        self.thread_files = Some(dir);
    }

    pub(super) fn handle_read_attachment(&self, thread: &str, id: &str) -> RequestOutcome {
        match self.recorded().meta(thread) {
            Ok(Some(_)) => {}
            Ok(None) => return error_outcome(ErrorCode::NoThread, "This thread no longer exists."),
            Err(e) => return error_outcome(ErrorCode::StorageError, &e),
        }
        let Some(dir) = self.recorded().attachments_dir(thread) else {
            return error_outcome(ErrorCode::InvalidRequest, "Invalid thread ID.");
        };
        match crate::attachments::read_attachment(&dir, id) {
            Ok((mime_type, width, height, data_base64)) => RequestOutcome {
                reply: Some(
                    WireReply::Attachment {
                        id: id.to_string(),
                        mime_type,
                        width,
                        height,
                        data_base64,
                    }
                    .into(),
                ),
                subscribe: None,
                broadcasts: Vec::new(),
            },
            Err(e) => error_outcome(ErrorCode::InvalidRequest, &e),
        }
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
        let Some(i) = self.turns.pending_delete_position(thread) else {
            return Effects::default();
        };
        let harness_key = self.turns.pending_delete_at(i).harness_key.clone();
        if result.is_ok() && warning.is_none() {
            if let Some(deleted) = self.turns.pending_delete_at_mut(i).in_flight.take()
                && let Err(err) = self.record().session_deleted(thread, &deleted.session_id)
            {
                store_failed(log, &err);
                let pending = self.turns.remove_pending_delete(i);
                self.refresh_idle_timers();
                return Effects {
                    broadcasts: Vec::new(),
                    replies: vec![PeerReply {
                        peer_id: pending.peer_id,
                        message: refusal_about(error_reply(ErrorCode::StorageError, &err), thread),
                        subscribe: None,
                    }],
                };
            }
            if !self.turns.pending_delete_at(i).remaining.is_empty() {
                return self.dispatch_deletes_for(&harness_key, log);
            }
        } else if result.is_err()
            && self
                .turns
                .pending_delete_at(i)
                .in_flight
                .as_ref()
                .is_some_and(|t| t.retired)
        {
            // Warn on retired-session delete errors instead of blocking delete; keep its row until delete_record so retries preserve the warning.
            let _ = self.turns.pending_delete_at_mut(i).in_flight.take();
            let _ = log.write(Event::Error, "could not delete a retired harness session");
            self.turns.pending_delete_at_mut(i).warning =
                Some("Could not delete an earlier session on the harness; its copy may remain.".to_string());
            if !self.turns.pending_delete_at(i).remaining.is_empty() {
                return self.dispatch_deletes_for(&harness_key, log);
            }
            let pending = self.turns.remove_pending_delete(i);
            let outcome = self.delete_record(thread, pending.warning.as_deref(), log);
            self.refresh_idle_timers();
            return Effects {
                broadcasts: outcome.broadcasts,
                replies: outcome
                    .reply
                    .map(|reply| PeerReply {
                        peer_id: pending.peer_id,
                        message: refusal_about(reply, thread),
                        subscribe: None,
                    })
                    .into_iter()
                    .collect(),
            };
        }
        let pending = self.turns.remove_pending_delete(i);
        let combined_warning = warning.or(pending.warning.as_deref());
        let outcome = match result {
            Ok(()) => self.delete_record(thread, combined_warning, log),
            Err(e) => error_outcome(ErrorCode::HarnessError, &e),
        };
        self.refresh_idle_timers();
        Effects {
            broadcasts: outcome.broadcasts,
            replies: outcome
                .reply
                .map(|reply| PeerReply {
                    peer_id: pending.peer_id,
                    message: refusal_about(reply, thread),
                    subscribe: None,
                })
                .into_iter()
                .collect(),
        }
    }

    pub(super) fn dispatch_deletes_for(&mut self, key: &HarnessKey, log: &mut Log) -> Effects {
        let mut unsupported = Vec::new();
        let mut finished = Vec::new();
        let ready = self
            .harnesses
            .harness(key)
            .is_some_and(crate::harness::Harness::is_initialized);
        let slot_instance = self
            .harnesses
            .instance_of(key)
            .map_or_else(|| crate::settings::OPENCODE_INSTANCE_ID.to_string(), str::to_string);
        if ready {
            let mut to_send: Vec<(usize, String, String)> = Vec::new();
            for (idx, pending) in self.turns.pending_deletes_mut().enumerate() {
                if pending.harness_key != *key || pending.in_flight.is_some() {
                    continue;
                }
                let mut dispatched = false;
                while let Some(target) = pending.remaining.pop_front() {
                    if self
                        .harnesses
                        .session_owned_by_other(&slot_instance, &pending.thread, &target.session_id)
                    {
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
                    .harness_mut(key)
                    .is_some_and(|h| h.delete_session(&thread, &sid));
                if !sent {
                    if let Some(pending) = self.turns.pending_delete_mut(idx) {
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
