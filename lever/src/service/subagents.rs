//! Subagent lifecycle, nested launcher tracking, and turn attribution.

use super::turns::WorkingSubagent;
use super::wire::{Broadcast, Effects, UNFOLLOWED_MESSAGE, subagent_event, unix_now};
use super::{HarnessKey, Service};
use crate::log::Log;
use crate::store::{SubagentOrigin, SubagentPatch, SubagentRecord};
use crowbar_protocol::lever::SubagentState;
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
        let is_new = self.recorded().working_subagent(&record.id).is_none();
        let title_changed = self
            .recorded()
            .working_subagent(&record.id)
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
        self.record().subagent_works(WorkingSubagent {
            thread_id: thread_id.to_string(),
            turn: recorded_turn,
            subagent_id: record.id.clone(),
            harness_session_id: harness_subagent_id.to_string(),
            title: record.title.clone(),
            started: record.started,
            stop_asked,
        });
        is_new || title_changed
    }

    /// Whether a newly reported subagent belongs to work the person stopped.
    pub(super) fn stop_for_new_subagent(
        &self,
        thread_id: &str,
        harness_subagent_id: &str,
        recorded_turn: u64,
    ) -> Option<Instant> {
        if self
            .thread_harness(thread_id)
            .and_then(|h| h.retired_turn_of(harness_subagent_id))
            == Some(recorded_turn)
            && self
                .recorded()
                .stopped_launch(thread_id, harness_subagent_id, recorded_turn)
        {
            return Some(Instant::now());
        }
        match self.launcher_session(thread_id, harness_subagent_id) {
            Some(session) => self
                .recorded()
                .stop_over_launcher(thread_id, session, harness_subagent_id, recorded_turn),
            None => self.recorded().stop_over_new_subagent(thread_id, recorded_turn),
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
        call: Option<&str>,
        broadcasts: &mut Vec<Broadcast>,
        log: &mut Log,
    ) -> Option<(u64, SubagentRecord)> {
        if self.recorded().being_deleted(thread_id)
            || self.subagent_owned_by_other_in_instance(thread_id, harness_subagent_id)
        {
            return None;
        }
        let turn = self.turn_for_subagent(thread_id, harness_subagent_id)?;
        self.record().heard_of_subagent_session(thread_id, harness_subagent_id);
        let patch = SubagentPatch {
            thread_id,
            turn_number: turn,
            harness_session_id: harness_subagent_id,
            title,
            origin: call.map_or(SubagentOrigin::Update, SubagentOrigin::Call),
            state: None,
            error: None,
        };
        let saved = self.record().subagent(&patch, unix_now());
        let (recorded_turn, record, _) = match saved {
            Ok(saved) => saved,
            Err(err) => {
                self.record().could_not_save(thread_id, &err, log);
                self.stop_untracked_subagent(thread_id, harness_subagent_id, turn);
                return None;
            }
        };
        if record.state == SubagentState::Working {
            let prev_stop = self
                .recorded()
                .working_subagent(&record.id)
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
        if self.recorded().being_deleted(thread_id)
            || self.subagent_owned_by_other_in_instance(thread_id, harness_subagent_id)
        {
            return Effects::default();
        }
        // Snapshot prior DB state so duplicate terminal updates emit no redundant broadcast.
        let before = self
            .recorded()
            .subagent_summary(thread_id, harness_subagent_id)
            .ok()
            .flatten();
        // Mark pre-restart subagents resumed only via launcher as failed (UNFOLLOWED_MESSAGE) since Lever gets no events.
        if from_launcher
            && state.is_none()
            && before
                .as_ref()
                .is_some_and(|(_, state, _)| *state != SubagentState::Working)
        {
            return Effects::default();
        }
        let origin = if state == Some(SubagentState::Working) || from_launcher && state == Some(SubagentState::Failed) {
            SubagentOrigin::Launch
        } else {
            SubagentOrigin::Update
        };
        let first_heard = self.record().heard_of_subagent_session(thread_id, harness_subagent_id);
        let (state, error) =
            if from_launcher && first_heard && before.is_some() && state == Some(SubagentState::Working) {
                // Keep thread marked in subagent_threads so a late parent wake from this subagent is still accepted.
                self.record().thread_had_subagent(thread_id);
                (Some(SubagentState::Failed), Some(UNFOLLOWED_MESSAGE))
            } else {
                (state, error)
            };
        let Some(turn) = self.turn_for_subagent(thread_id, harness_subagent_id) else {
            return Effects::default();
        };
        let existing_id = self
            .recorded()
            .working_subagent_of_session(thread_id, harness_subagent_id)
            .map(|s| s.subagent_id.clone());
        // Known subagents keep their own stop_asked so a later turn's Stop does not catch older subagents.
        let stop_asked = match existing_id
            .as_deref()
            .and_then(|id| self.recorded().working_subagent(id))
        {
            Some(sub) => sub.stop_asked,
            None => self.stop_for_new_subagent(thread_id, harness_subagent_id, turn),
        };
        let effective_state = match state {
            Some(SubagentState::Interrupted)
                if stop_asked.is_some() || matches!(&before, Some((_, SubagentState::Stopped, _))) =>
            {
                Some(SubagentState::Stopped)
            }
            other => other,
        };
        let now = unix_now();
        let patch = SubagentPatch {
            thread_id,
            turn_number: turn,
            harness_session_id: harness_subagent_id,
            title,
            origin,
            state: effective_state.clone(),
            error,
        };
        let mut broadcasts = Vec::new();
        let saved = self.record().subagent(&patch, now);
        let (recorded_turn, record, ended_unsaved) = match saved {
            Ok(saved) => saved,
            Err(err) => {
                self.record().could_not_save(thread_id, &err, log);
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
                    && let Some(active) = self.record().subagent_let_go(&sub_id)
                {
                    let err_owned = error.map(str::to_string);
                    self.record().keep_subagent_end(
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
                    broadcasts.extend(self.stop_subagent_images(thread_id, &active.subagent_id));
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
                        at: None,
                        seq: None,
                        messages: Vec::new(),
                        acts: Vec::new(),
                    };
                    broadcasts.push(Broadcast {
                        thread_id: thread_id.to_string(),
                        message: subagent_event(thread_id, active.turn, &synthetic),
                    });
                    self.finish_foreground_commands(thread_id, active.turn, Some(&synthetic.id));
                    self.work_beside_a_turn_ended(thread_id);
                }
                return Effects {
                    broadcasts,
                    replies: Vec::new(),
                };
            }
        };
        // Overlay unsaved endings so `before` compares against logical state rather than stale DB rows.
        let before = if ended_unsaved {
            before.map(|(title, _, _)| (title, record.state.clone(), record.error.clone()))
        } else {
            before
        };
        let tracked_changed = if record.state == SubagentState::Working {
            self.track_working_subagent(thread_id, recorded_turn, harness_subagent_id, &record, stop_asked)
        } else {
            let launcher = self.launcher_session(thread_id, harness_subagent_id).map(str::to_owned);
            let was_working = self.record().subagent_stopped_working(
                &patch,
                recorded_turn,
                &record,
                stop_asked.is_some(),
                launcher.as_deref(),
            );
            broadcasts.extend(
                self.record()
                    .flush_subagent_text(thread_id, recorded_turn, &record.id, None, log),
            );
            broadcasts.extend(self.withdraw_requests(
                |w| w.thread_id == thread_id && w.record.subagent.as_deref() == Some(record.id.as_str()),
                log,
            ));
            broadcasts.extend(self.stop_subagent_images(thread_id, &record.id));
            if was_working {
                self.finish_foreground_commands(thread_id, recorded_turn, Some(&record.id));
                self.work_beside_a_turn_ended(thread_id);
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
            .recorded()
            .working_subagent_of_session(thread_id, harness_subagent_id)
            .is_some();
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

    fn launcher_session(&self, thread_id: &str, harness_subagent_id: &str) -> Option<&str> {
        self.thread_harness(thread_id)?.launcher_of(harness_subagent_id)
    }

    /// The working subagent of a thread that launched a nested one.
    pub(super) fn launcher(&self, thread_id: &str, harness_subagent_id: &str) -> Option<&WorkingSubagent> {
        let launcher_sid = self.launcher_session(thread_id, harness_subagent_id)?;
        self.recorded().working_subagent_of_session(thread_id, launcher_sid)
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
                let launcher_sid = self.launcher_session(thread_id, harness_subagent_id)?;
                self.recorded().subagent_turn(thread_id, launcher_sid).ok().flatten()
            })
            .or_else(|| {
                self.thread_harness(thread_id)
                    .and_then(|h| h.retired_turn_of(harness_subagent_id))
            })
            .or_else(|| self.turn_for_update(thread_id))
    }
}
