//! Subagent lifecycle, nested launcher tracking, and turn attribution.

use super::turns::WorkingSubagent;
use super::wire::{
    Broadcast, Effects, UNFOLLOWED_MESSAGE, store_failed, subagent_event, subagent_text_event, unix_now,
};
use super::{HarnessKey, Service};
use crate::log::Log;
use crate::store::{SubagentPatch, SubagentRecord};
use crowbar_protocol::lever::{SubagentState, TurnState};
use std::time::Instant;

pub(super) struct SubagentUpdate<'a> {
    pub(super) title: Option<&'a str>,
    pub(super) state: Option<SubagentState>,
    pub(super) error: Option<&'a str>,
    pub(super) from_launcher: bool,
}

impl Service {
    pub(super) fn track_working_subagent(
        &mut self,
        thread_id: &str,
        recorded_turn: u64,
        harness_subagent_id: &str,
        record: &SubagentRecord,
        stop_asked: Option<Instant>,
    ) -> bool {
        let is_new = !self.turns.working_subagents.contains_key(&record.id);
        let title_changed = self
            .turns
            .working_subagents
            .get(&record.id)
            .is_some_and(|existing| existing.title != record.title);
        // Apply Stop to subagents first reported after their parent turn or thread was already stopped.
        let stop_asked = stop_asked.or_else(|| {
            is_new
                .then(|| self.stop_for_new_subagent(thread_id, harness_subagent_id, recorded_turn))
                .flatten()
        });
        if is_new
            && stop_asked.is_some()
            && let Some(harness) = self.thread_harness_mut(thread_id)
        {
            harness.cancel_session(harness_subagent_id);
        }
        self.clear_idle_since(&HarnessKey::Thread(thread_id.to_string()));
        self.turns.subagent_threads.insert(thread_id.to_string());
        self.turns.working_subagents.insert(
            record.id.clone(),
            WorkingSubagent {
                thread_id: thread_id.to_string(),
                turn: recorded_turn,
                subagent_id: record.id.clone(),
                harness_session_id: harness_subagent_id.to_string(),
                title: record.title.clone(),
                started: record.started,
                stop_asked,
            },
        );
        is_new || title_changed
    }

    /// When a subagent Lever first hears of belongs to work the person asked
    /// to stop: the thread's turn it is recorded in was asked to stop, or
    /// has ended stopped and is the thread's newest.
    pub(super) fn stop_for_new_subagent(
        &self,
        thread_id: &str,
        harness_subagent_id: &str,
        recorded_turn: u64,
    ) -> Option<Instant> {
        if let Some(launcher) = self.launcher(thread_id, harness_subagent_id) {
            return launcher.stop_asked;
        }
        // Apply held Stops even to subagents started silently after Stop.
        if self.turns.held_stops.contains(thread_id) {
            return Some(Instant::now());
        }
        if let Some(active) = self.turns.working_turns.get(thread_id) {
            return active.stop_asked.filter(|_| active.turn == recorded_turn);
        }
        match self.store.latest_turn(thread_id) {
            Ok(Some((turn, TurnState::Stopped, _))) if turn == recorded_turn => Some(Instant::now()),
            _ => None,
        }
    }

    /// Ensures a subagent row exists in the store for `(thread_id, harness_subagent_id)`.
    /// If this creates or marks a working subagent for the first time, tracks it
    /// in `working_subagents` and pushes a `subagent` event to `broadcasts`.
    pub(super) fn ensure_subagent(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        title: Option<&str>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<(u64, SubagentRecord)> {
        if self.turns.deleting(thread_id) || self.subagent_owned_by_other_in_instance(thread_id, harness_subagent_id) {
            return None;
        }
        let turn = self.turn_for_subagent(thread_id, harness_subagent_id)?;
        self.turns.insert_harness_child(thread_id, harness_subagent_id);
        let patch = SubagentPatch {
            thread_id,
            turn_number: turn,
            harness_session_id: harness_subagent_id,
            title,
            state: None,
            error: None,
        };
        let (recorded_turn, mut record) = match self.store.upsert_subagent(&patch, unix_now()) {
            Ok(saved) => saved,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                self.stop_untracked_subagent(thread_id, harness_subagent_id, turn);
                return None;
            }
        };
        self.journal.overlay_subagent(&mut record);
        if record.state == SubagentState::Working {
            let prev_stop = self
                .turns
                .working_subagents
                .get(&record.id)
                .and_then(|existing| existing.stop_asked);
            if self.track_working_subagent(thread_id, recorded_turn, harness_subagent_id, &record, prev_stop) {
                broadcasts.push(Broadcast {
                    thread_id: thread_id.to_string(),
                    message: subagent_event(thread_id, recorded_turn, &record),
                });
            }
        }
        Some((recorded_turn, record))
    }

    pub(super) fn handle_subagent_updated(
        &mut self,
        thread_id: &str,
        harness_subagent_id: &str,
        update: SubagentUpdate<'_>,
        log: &mut Log,
    ) -> Effects {
        let SubagentUpdate {
            title,
            state,
            error,
            from_launcher,
        } = update;
        if self.turns.deleting(thread_id) || self.subagent_owned_by_other_in_instance(thread_id, harness_subagent_id) {
            return Effects::default();
        }
        // Snapshot prior DB state so duplicate terminal updates emit no redundant broadcast.
        let before = self
            .store
            .subagent_summary(thread_id, harness_subagent_id)
            .ok()
            .flatten();
        // Mark pre-restart subagents resumed only via launcher as failed (UNFOLLOWED_MESSAGE) since Lever gets no events.
        let first_heard = self.turns.insert_harness_child(thread_id, harness_subagent_id);
        let (state, error) =
            if from_launcher && first_heard && before.is_some() && state == Some(SubagentState::Working) {
                // Keep thread marked in subagent_threads so a late parent wake from this subagent is still accepted.
                self.turns.subagent_threads.insert(thread_id.to_string());
                (Some(SubagentState::Failed), Some(UNFOLLOWED_MESSAGE))
            } else {
                (state, error)
            };
        let Some(turn) = self.turn_for_subagent(thread_id, harness_subagent_id) else {
            return Effects::default();
        };
        let existing_id = self
            .turns
            .working_subagents
            .values()
            .find(|s| s.thread_id == thread_id && s.harness_session_id == harness_subagent_id)
            .map(|s| s.subagent_id.clone());
        // Known subagents keep their own stop_asked so a later turn's Stop does not catch older subagents.
        let stop_asked = match existing_id
            .as_deref()
            .and_then(|id| self.turns.working_subagents.get(id))
        {
            Some(sub) => sub.stop_asked,
            None => self.stop_for_new_subagent(thread_id, harness_subagent_id, turn),
        };
        let effective_state = match state {
            Some(SubagentState::Interrupted) if stop_asked.is_some() => Some(SubagentState::Stopped),
            other => other,
        };
        let now = unix_now();
        let patch = SubagentPatch {
            thread_id,
            turn_number: turn,
            harness_session_id: harness_subagent_id,
            title,
            state: effective_state.clone(),
            error,
        };
        let mut broadcasts = Vec::new();
        let (recorded_turn, mut record) = match self.store.upsert_subagent(&patch, now) {
            Ok(saved) => saved,
            Err(err) => {
                self.could_not_save(thread_id, &err, log);
                if existing_id.is_none()
                    && !matches!(
                        effective_state,
                        Some(
                            SubagentState::Done
                                | SubagentState::Stopped
                                | SubagentState::Interrupted
                                | SubagentState::Failed
                        )
                    )
                {
                    self.stop_untracked_subagent(thread_id, harness_subagent_id, turn);
                }
                // Release terminal subagents and queue their ending in journal on store error so the thread never wedges.
                if let Some(terminal) = match effective_state {
                    Some(SubagentState::Done) => Some(SubagentState::Done),
                    Some(SubagentState::Stopped) => Some(SubagentState::Stopped),
                    Some(SubagentState::Interrupted) => Some(SubagentState::Interrupted),
                    Some(SubagentState::Failed) => Some(SubagentState::Failed),
                    _ => None,
                } && let Some(sub_id) = existing_id
                    && let Some(active) = self.turns.working_subagents.remove(&sub_id)
                {
                    let err_owned = error.map(str::to_string);
                    self.journal.push_subagent_ending(
                        &active.thread_id,
                        &active.subagent_id,
                        terminal.clone(),
                        err_owned.clone(),
                    );
                    broadcasts.extend(self.withdraw_requests(
                        |w| {
                            w.thread_id == thread_id
                                && w.record.subagent.as_deref() == Some(active.subagent_id.as_str())
                        },
                        log,
                    ));
                    let synthetic = SubagentRecord {
                        id: active.subagent_id,
                        title: title
                            .map(str::trim)
                            .filter(|s| !s.is_empty())
                            .map(str::to_string)
                            .unwrap_or(active.title),
                        state: terminal,
                        error: err_owned,
                        started: active.started,
                        ended: Some(now),
                        messages: Vec::new(),
                        acts: Vec::new(),
                    };
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: subagent_event(thread_id, active.turn, &synthetic),
                    });
                    if !self.turns.working_turns.contains_key(thread_id)
                        && !self.turns.working_subagents.values().any(|s| s.thread_id == thread_id)
                    {
                        self.end_turn_in_fulcrum(thread_id);
                    }
                }
                return Effects {
                    broadcasts,
                    replies: Vec::new(),
                };
            }
        };
        // Overlay unsaved endings so `before` compares against logical state rather than stale DB rows.
        let before = if self.journal.overlay_subagent(&mut record) {
            before.map(|(title, _, _)| (title, record.state.clone(), record.error.clone()))
        } else {
            before
        };
        let tracked_changed = if record.state == SubagentState::Working {
            self.track_working_subagent(thread_id, recorded_turn, harness_subagent_id, &record, stop_asked)
        } else {
            let was_working = self.turns.working_subagents.remove(&record.id).is_some();
            if was_working {
                self.turns.heard_from(thread_id);
            }
            broadcasts.extend(self.flush_subagent_redactors(thread_id, recorded_turn, &record.id, None, log));
            broadcasts.extend(self.withdraw_requests(
                |w| w.thread_id == thread_id && w.record.subagent.as_deref() == Some(record.id.as_str()),
                log,
            ));
            if was_working
                && !self.turns.working_turns.contains_key(thread_id)
                && !self.turns.working_subagents.values().any(|s| s.thread_id == thread_id)
            {
                self.end_turn_in_fulcrum(thread_id);
            }
            was_working
        };
        let unchanged = before.is_some_and(|(title, state, error)| {
            title == record.title && state == record.state && error == record.error
        });
        if tracked_changed || !unchanged {
            broadcasts.push(Broadcast {
                thread_id: thread_id.to_string(),
                message: subagent_event(thread_id, recorded_turn, &record),
            });
        }
        Effects {
            broadcasts,
            replies: Vec::new(),
        }
    }

    /// A subagent Lever could not record, and so does not follow, that belongs
    /// to work the person stopped: with nothing to stop it by, the harness is
    /// stopped.
    pub(super) fn stop_untracked_subagent(&mut self, thread_id: &str, harness_subagent_id: &str, turn: u64) {
        let tracked = self
            .turns
            .working_subagents
            .values()
            .any(|s| s.thread_id == thread_id && s.harness_session_id == harness_subagent_id);
        if !tracked
            && self
                .stop_for_new_subagent(thread_id, harness_subagent_id, turn)
                .is_some()
        {
            self.request_kill_for_thread(
                thread_id,
                "a subagent went on under a Stop, and Lever could not record it",
            );
        }
    }

    /// Flushes and removes buffered streaming PNG redactors for `subagent_id`
    /// (optionally keeping `exclude_role` open during a role switch), storing
    /// any non-empty tail and returning `subagent-text` broadcasts for live
    /// subscribers.
    pub(super) fn flush_subagent_redactors(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: &str,
        exclude_role: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let prefix = format!("{subagent_id}:");
        let mut keys: Vec<(String, String)> = self
            .turns
            .text_redactors
            .keys()
            .filter(|(tid, stream)| {
                tid == thread_id
                    && stream
                        .strip_prefix(&prefix)
                        .is_some_and(|role| exclude_role != Some(role))
            })
            .cloned()
            .collect();
        keys.sort();
        let mut broadcasts = Vec::new();
        for key in keys {
            if let Some(mut redactor) = self.turns.text_redactors.remove(&key) {
                let tail = redactor.flush();
                let role = key.1.strip_prefix(&prefix).unwrap_or("answer");
                if !tail.is_empty() {
                    match self
                        .store
                        .append_subagent_message(thread_id, subagent_id, role, &tail, unix_now())
                    {
                        Ok(Some(lead)) => {
                            broadcasts.push(Broadcast {
                                thread_id: thread_id.to_string(),
                                message: subagent_text_event(
                                    thread_id,
                                    turn,
                                    subagent_id,
                                    role,
                                    format!("{lead}{tail}"),
                                ),
                            });
                        }
                        Ok(None) => {}
                        Err(err) => store_failed(log, &err),
                    }
                }
            }
        }
        broadcasts
    }

    pub(super) fn end_subagent(
        &mut self,
        thread_id: &str,
        turn: u64,
        subagent_id: &str,
        state: SubagentState,
        error: Option<&str>,
        log: &mut Log,
    ) -> Vec<Broadcast> {
        let broadcasts = self.flush_subagent_redactors(thread_id, turn, subagent_id, None, log);
        if let Err(err) = self
            .store
            .finish_subagent(thread_id, subagent_id, &state, error, unix_now())
        {
            store_failed(log, &err);
            self.journal
                .push_subagent_ending(thread_id, subagent_id, state, error.map(str::to_string));
        }
        broadcasts
    }

    /// The working subagent of a thread that launched a nested one.
    pub(super) fn launcher(&self, thread_id: &str, harness_subagent_id: &str) -> Option<&WorkingSubagent> {
        let launcher_sid = self.thread_harness(thread_id)?.launcher_of(harness_subagent_id)?;
        self.turns
            .working_subagents
            .values()
            .find(|s| s.thread_id == thread_id && s.harness_session_id == launcher_sid)
    }

    /// The turn a subagent's update belongs to: a nested subagent's is the
    /// turn of the subagent that launched it (whether still working or already
    /// recorded in SQLite), a delayed direct subagent from a retired pre-move
    /// session keeps that session's turn, and otherwise the thread's current or
    /// latest turn.
    pub(super) fn turn_for_subagent(&self, thread_id: &str, harness_subagent_id: &str) -> Option<u64> {
        self.launcher(thread_id, harness_subagent_id)
            .map(|s| s.turn)
            .or_else(|| {
                let launcher_sid = self.thread_harness(thread_id)?.launcher_of(harness_subagent_id)?;
                self.store.subagent_turn(thread_id, launcher_sid).ok().flatten()
            })
            .or_else(|| {
                self.thread_harness(thread_id)
                    .and_then(|h| h.retired_turn_of(harness_subagent_id))
            })
            .or_else(|| self.turn_for_update(thread_id))
    }
}
