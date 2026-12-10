//! Thread CRUD, metadata, discovery/history import, project moves, and lifecycle.

use super::Store;
use super::records::*;
use crate::harness::{STARTING_MODE, SessionHistory};
use crate::settings::OPENCODE_INSTANCE_ID;
use crate::sys;
use crowbar_protocol::lever::{ActState, SubagentState, ThreadState, TurnOrigin, TurnState};
use rusqlite::{OptionalExtension, params};
use std::collections::{HashMap, HashSet};

/// Where a place in an answer falls in the answer as kept, with its images
/// taken out: as far in as what came before the place comes to once kept.
/// An act read from a harness's history is placed in the answer as the
/// harness told it, and shows by its place in the answer Lever keeps.
fn place_in_kept(answer: &str, kept: &str, at: u64) -> u64 {
    let mut at = usize::try_from(at).unwrap_or(usize::MAX).min(answer.len());
    while !answer.is_char_boundary(at) {
        at -= 1;
    }
    if answer.len() == kept.len() {
        return at as u64;
    }
    let mut place = super::strip_base64_png_payloads(&answer[..at]).len().min(kept.len());
    while !kept.is_char_boundary(place) {
        place -= 1;
    }
    place as u64
}

impl Store {
    fn thread_instance_scope(&self, thread_id: &str) -> Result<String, String> {
        let inst: Option<String> = self
            .conn
            .query_row(
                "SELECT COALESCE(harness_instance, ?2) FROM threads WHERE id = ?1",
                params![thread_id, OPENCODE_INSTANCE_ID],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| format!("could not read thread harness instance: {e}"))?;
        Ok(inst.unwrap_or_else(|| OPENCODE_INSTANCE_ID.to_string()))
    }

    pub fn thread_meta(&self, thread_id: &str) -> Result<Option<ThreadMeta>, String> {
        type Row = (
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            bool,
            bool,
        );
        let row: Option<Row> = self
            .conn
            .query_row(
                "SELECT cwd, harness_instance, harness_name, harness_session_id, model, mode, effort, needs_history, needs_handoff FROM threads WHERE id = ?1",
                params![thread_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query thread: {e}"))?;
        let Some((
            cwd,
            harness_instance,
            harness_name,
            harness_session_id,
            model,
            mode,
            effort,
            needs_history,
            needs_handoff,
        )) = row
        else {
            return Ok(None);
        };
        let latest_turn: Option<u64> = self
            .conn
            .query_row(
                "SELECT MAX(turn_number) FROM turns WHERE thread_id = ?1",
                params![thread_id],
                |r| r.get::<_, Option<i64>>(0),
            )
            .optional()
            .map_err(|e| format!("could not query latest turn: {e}"))?
            .flatten()
            .map(|n| n as u64);
        let working_turn: Option<u64> = self
            .conn
            .query_row(
                "SELECT turn_number FROM turns WHERE thread_id = ?1 AND state = 'working' \
                 ORDER BY turn_number DESC LIMIT 1",
                params![thread_id],
                |r| r.get::<_, i64>(0),
            )
            .optional()
            .map_err(|e| format!("could not query working turn: {e}"))?
            .map(|n| n as u64);
        Ok(Some(ThreadMeta {
            cwd,
            harness_instance,
            harness_name,
            harness_session_id,
            model,
            effort,
            mode: mode.unwrap_or_else(|| STARTING_MODE.to_string()),
            latest_turn,
            working_turn,
            needs_history,
            needs_handoff,
        }))
    }

    /// Moves a thread to a project folder, clearing its previous harness
    /// session ID (and remembering it as ignored, associated with `thread_id`
    /// so discovery does not re-import it as a second thread and deleting the
    /// thread still asks the harness to delete retired sessions) and marking
    /// whether the next fresh session must be handed the thread's prior turns.
    pub fn move_thread_to_project(
        &self,
        thread_id: &str,
        new_cwd: &str,
        needs_handoff: bool,
        old_session_id: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        self.all_or_none("move thread to project", || {
            let instance_id = self.thread_instance_scope(thread_id)?;
            self.conn
                .execute(
                    "UPDATE threads SET cwd = ?1, harness_session_id = NULL, needs_handoff = ?2, updated_at = ?3 \
                     WHERE id = ?4",
                    params![new_cwd, needs_handoff, now, thread_id],
                )
                .map_err(|e| format!("could not update thread project folder: {e}"))?;
            if let Some(sid) = old_session_id.filter(|s| !s.is_empty()) {
                self.conn
                    .execute(
                        "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id) \
                         VALUES (?1, ?2, 'moved', ?3, ?4) \
                         ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET reason = excluded.reason, thread_id = excluded.thread_id",
                        params![instance_id, sid, now, thread_id],
                    )
                    .map_err(|e| format!("could not record moved session: {e}"))?;
                self.forget_quiet_session(&instance_id, sid)?;
            }
            Ok(())
        })
    }

    /// Returns harness session IDs previously retired by `thread_id` (e.g.
    /// before moving to a project folder) so deleting the thread also asks the
    /// harness to delete those transcripts. Excludes any session ID currently
    /// owned by a live thread in the same harness instance.
    pub fn retired_sessions_for_thread(&self, thread_id: &str) -> Result<Vec<String>, String> {
        let instance_id = self.thread_instance_scope(thread_id)?;
        let mut stmt = self
            .conn
            .prepare(
                "SELECT harness_session_id FROM ignored_sessions \
                 WHERE thread_id = ?1 AND harness_instance = ?2 AND harness_session_id <> '' \
                 AND harness_session_id NOT IN ( \
                     SELECT harness_session_id FROM threads \
                     WHERE COALESCE(harness_instance, ?3) = ?2 \
                       AND harness_session_id IS NOT NULL AND harness_session_id <> '' \
                 ) \
                 ORDER BY created_at ASC",
            )
            .map_err(|e| format!("could not prepare retired sessions query: {e}"))?;
        let rows = stmt
            .query_map(params![thread_id, instance_id, OPENCODE_INSTANCE_ID], |r| {
                r.get::<_, String>(0)
            })
            .map_err(|e| format!("could not query retired sessions: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("could not read retired sessions: {e}"))
    }

    /// Persists that `session_id` has been deleted on the harness for
    /// `thread_id` so a partial failure on a later session never retries an
    /// already-deleted session.
    pub fn mark_session_deleted(&self, thread_id: &str, session_id: &str, now: i64) -> Result<(), String> {
        if session_id.is_empty() {
            return Ok(());
        }
        self.all_or_none("mark deleted session", || {
            let instance_id = self.thread_instance_scope(thread_id)?;
            self.conn
                .execute(
                    "UPDATE threads SET harness_session_id = NULL WHERE id = ?1 AND harness_session_id = ?2",
                    params![thread_id, session_id],
                )
                .map_err(|e| format!("could not clear deleted session id: {e}"))?;
            self.conn
                .execute(
                    "INSERT INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at, thread_id) \
                     VALUES (?1, ?2, 'deleted', ?3, NULL) \
                     ON CONFLICT(harness_instance, harness_session_id) DO UPDATE SET reason = 'deleted', thread_id = NULL",
                    params![instance_id, session_id, now],
                )
                .map_err(|e| format!("could not record deleted session: {e}"))?;
            self.forget_quiet_session(&instance_id, session_id)?;
            Ok(())
        })
    }

    /// Clears the pending history-handoff flag once a fresh session has
    /// received the thread's prior turns.
    pub fn clear_needs_handoff(&self, thread_id: &str) -> Result<(), String> {
        self.conn
            .execute("UPDATE threads SET needs_handoff = 0 WHERE id = ?1", params![thread_id])
            .map_err(|e| format!("could not clear thread handoff flag: {e}"))?;
        Ok(())
    }

    /// Returns `(known_thread_sessions, known_subagents_and_ignored)` for one
    /// harness instance so session discovery skips sessions Lever already owns
    /// or has already classified as subagents/ignored in that instance.
    pub fn known_harness_sessions(&self, instance_id: &str) -> Result<(HashSet<String>, HashSet<String>), String> {
        let mut owned = HashSet::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT harness_session_id FROM threads \
                     WHERE COALESCE(harness_instance, ?2) = ?1 \
                       AND harness_session_id IS NOT NULL AND harness_session_id <> ''",
                )
                .map_err(|e| format!("could not prepare known thread sessions query: {e}"))?;
            let rows = stmt
                .query_map(params![instance_id, OPENCODE_INSTANCE_ID], |r| r.get::<_, String>(0))
                .map_err(|e| format!("could not query known thread sessions: {e}"))?;
            for row in rows {
                owned.insert(row.map_err(|e| format!("could not read known thread session: {e}"))?);
            }
        }
        let mut ignored = HashSet::new();
        {
            let mut stmt = self
                .conn
                .prepare(
                    "SELECT s.harness_session_id FROM subagents s \
                     JOIN threads t ON t.id = s.thread_id \
                     WHERE COALESCE(t.harness_instance, ?2) = ?1 AND s.harness_session_id <> '' \
                     UNION \
                     SELECT harness_session_id FROM ignored_sessions WHERE harness_instance = ?1",
                )
                .map_err(|e| format!("could not prepare ignored sessions query: {e}"))?;
            let rows = stmt
                .query_map(params![instance_id, OPENCODE_INSTANCE_ID], |r| r.get::<_, String>(0))
                .map_err(|e| format!("could not query ignored sessions: {e}"))?;
            for row in rows {
                ignored.insert(row.map_err(|e| format!("could not read ignored session: {e}"))?);
            }
        }
        Ok((owned, ignored))
    }

    /// Sessions a harness instance's own export found empty or archived, by the
    /// `updated` stamp they had then: not looked at again until it changes.
    pub fn quiet_sessions(&self, instance_id: &str) -> Result<HashMap<String, String>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT harness_session_id, stamp FROM quiet_sessions WHERE harness_instance = ?1")
            .map_err(|e| format!("could not read quiet sessions: {e}"))?;
        let rows = stmt
            .query_map(params![instance_id], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|e| format!("could not read quiet sessions: {e}"))?;
        rows.collect::<Result<_, _>>()
            .map_err(|e| format!("could not read quiet sessions: {e}"))
    }

    pub fn remember_quiet_session(
        &self,
        instance_id: &str,
        harness_session_id: &str,
        stamp: &str,
    ) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR REPLACE INTO quiet_sessions (harness_instance, harness_session_id, stamp) VALUES (?1, ?2, ?3)",
                params![instance_id, harness_session_id, stamp],
            )
            .map_err(|e| format!("could not record a quiet session: {e}"))?;
        Ok(())
    }

    /// Remembers a harness session ID that must never be listed as a top-level
    /// thread (a subagent session or a deleted session whose copy may remain).
    pub fn remember_ignored_session(
        &self,
        instance_id: &str,
        harness_session_id: &str,
        reason: &str,
        now: i64,
    ) -> Result<(), String> {
        if harness_session_id.is_empty() {
            return Ok(());
        }
        self.conn
            .execute(
                "INSERT OR IGNORE INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at) VALUES (?1, ?2, ?3, ?4)",
                params![instance_id, harness_session_id, reason, now],
            )
            .map_err(|e| format!("could not record ignored session: {e}"))?;
        self.forget_quiet_session(instance_id, harness_session_id)
    }

    fn forget_quiet_session(&self, instance_id: &str, harness_session_id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "DELETE FROM quiet_sessions WHERE harness_instance = ?1 AND harness_session_id = ?2",
                params![instance_id, harness_session_id],
            )
            .map_err(|e| format!("could not forget a quiet session: {e}"))?;
        Ok(())
    }

    /// Looks up a thread by its `(harness_instance, harness_session_id)`,
    /// returning `(thread_id, title, updated_at, needs_history)` if present.
    pub fn thread_by_harness_session(
        &self,
        instance_id: &str,
        harness_session_id: &str,
    ) -> Result<Option<(String, String, i64, bool)>, String> {
        self.conn
            .query_row(
                "SELECT id, title, updated_at, needs_history FROM threads \
                 WHERE COALESCE(harness_instance, ?3) = ?1 AND harness_session_id = ?2 LIMIT 1",
                params![instance_id, harness_session_id, OPENCODE_INSTANCE_ID],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| format!("could not query thread by harness session: {e}"))
    }

    /// Records a newly discovered external session as a thread whose history
    /// will be read from the harness when opened (`needs_history = 1`).
    #[expect(
        clippy::too_many_arguments,
        reason = "row insertion helper maps directly onto threads table columns"
    )]
    pub fn create_discovered_thread(
        &self,
        id: &str,
        title: &str,
        cwd: &str,
        harness_instance: Option<&str>,
        harness_name: Option<&str>,
        harness_session_id: &str,
        mode: &str,
        created: i64,
        updated: i64,
    ) -> Result<(), String> {
        let safe_title = super::strip_base64_png_payloads(title);
        self.all_or_none("create discovered thread", || {
            self.conn
                .execute(
                    "INSERT INTO threads (id, title, cwd, harness_instance, harness_name, harness_session_id, mode, needs_history, title_by, created_at, updated_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, 1, 'harness', ?8, ?9)",
                    params![
                        id,
                        safe_title.as_ref(),
                        cwd,
                        harness_instance,
                        harness_name,
                        harness_session_id,
                        mode,
                        created,
                        updated
                    ],
                )
                .map_err(|e| format!("could not create discovered thread: {e}"))?;
            self.forget_quiet_session(
                harness_instance.unwrap_or(OPENCODE_INSTANCE_ID),
                harness_session_id,
            )
        })
    }

    /// Updates the title or timestamp of an unopened discovered thread when
    /// newer metadata arrives from the harness store. Returns `true` if the row
    /// changed.
    pub fn update_discovered_thread(&self, thread_id: &str, title: Option<&str>, updated: i64) -> Result<bool, String> {
        let safe_title = title.map(|t| super::strip_base64_png_payloads(t).into_owned());
        let changed = self
            .conn
            .execute(
                "UPDATE threads \
                 SET title = CASE WHEN title_by IN ('model', 'person') THEN title ELSE COALESCE(?1, title) END, \
                     updated_at = MAX(updated_at, ?2) \
                 WHERE id = ?3 AND needs_history = 1 \
                   AND ((?1 IS NOT NULL AND title <> ?1 AND COALESCE(title_by, 'harness') = 'harness') \
                        OR updated_at < ?2)",
                params![safe_title.as_deref(), updated, thread_id],
            )
            .map_err(|e| format!("could not update discovered thread: {e}"))?;
        Ok(changed > 0)
    }

    /// Atomically writes an imported [`SessionHistory`] into a discovered
    /// thread's record and clears `needs_history`. All turns, acts, notes, and
    /// subagents are committed together or rolled back on failure.
    /// The thread keeps a Model or effort the person chose before it was
    /// opened, and otherwise takes the session's own. It keeps its mode: a
    /// harness reports its own default for a loaded session, and the mode is
    /// the person's, chosen for each message.
    pub fn import_thread_history(
        &self,
        thread_id: &str,
        history: &SessionHistory,
        fallback_title: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        self.all_or_none("import thread history", || {
            let row: Option<(String, i64, i64, bool)> = self
                .conn
                .query_row(
                    "SELECT title, created_at, updated_at, needs_history FROM threads WHERE id = ?1",
                    params![thread_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                )
                .optional()
                .map_err(|e| format!("could not query thread for history import: {e}"))?;
            let Some((cur_title, created_at, updated_at, needs_history)) = row else {
                return Err(format!("there is no thread {thread_id}"));
            };
            if !needs_history {
                return Ok(());
            }

            let turn_time = updated_at.max(created_at);
            let mut act_seq: i64 = 0;
            let mut note_seq: i64 = 0;
            let mut sub_seq: i64 = 0;

            for (idx, turn) in history.turns.iter().enumerate() {
                let turn_number = (idx + 1) as i64;
                let safe_message = super::strip_base64_png_payloads(&turn.message);
                let safe_answer = super::strip_base64_png_payloads(&turn.answer);
                self.conn
                    .execute(
                        "INSERT INTO turns (thread_id, turn_number, message, context, answer, state, mode, origin, created_at, ended_at) \
                         VALUES (?1, ?2, ?3, NULL, ?4, 'done', NULL, ?5, ?6, ?7)",
                        params![
                            thread_id,
                            turn_number,
                            safe_message.as_ref(),
                            safe_answer.as_ref(),
                            turn.origin.as_ref().map(TurnOrigin::as_str),
                            created_at,
                            turn_time,
                        ],
                    )
                    .map_err(|e| format!("could not insert imported turn: {e}"))?;

                for act in &turn.acts {
                    act_seq += 1;
                    let act_id = format!("act-{}", sys::random_hex(6));
                    let safe_title = super::strip_base64_png_payloads(&act.title);
                    let safe_detail = super::sanitize_act_detail_for_storage(act.detail.as_deref());
                    self.conn
                        .execute(
                            "INSERT OR IGNORE INTO acts (id, thread_id, turn_number, harness_call_id, kind, title, state, detail, seq, at) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                            params![
                                act_id,
                                thread_id,
                                turn_number,
                                act.harness_call_id,
                                act.kind,
                                safe_title.as_ref(),
                                act.state,
                                safe_detail.as_deref(),
                                act_seq,
                                act.at.map(|at| place_in_kept(&turn.answer, &safe_answer, at) as i64),
                            ],
                        )
                        .map_err(|e| format!("could not insert imported act: {e}"))?;
                }

                for (raw_json, plain_text) in &turn.notes {
                    note_seq += 1;
                    let note_id = format!("note-{}", sys::random_hex(6));
                    let safe_raw = super::sanitize_json_str_for_storage(raw_json);
                    let safe_plain = super::strip_base64_png_payloads(plain_text);
                    self.conn
                        .execute(
                            "INSERT INTO notes (id, thread_id, turn_number, raw_json, plain_text, after_turn, seq) \
                             VALUES (?1, ?2, ?3, ?4, ?5, 0, ?6)",
                            params![
                                note_id,
                                thread_id,
                                turn_number,
                                safe_raw.as_ref(),
                                safe_plain.as_ref(),
                                note_seq
                            ],
                        )
                        .map_err(|e| format!("could not insert imported note: {e}"))?;
                }

                for sub in &turn.subagents {
                    sub_seq += 1;
                    let sub_id = format!("sub-{}", sys::random_hex(6));
                    let safe_sub_title = super::strip_base64_png_payloads(&sub.title);
                    let safe_sub_error = sub
                        .error
                        .as_deref()
                        .map(|e| super::strip_base64_png_payloads(e).into_owned());
                    let inserted = self
                        .conn
                        .execute(
                            "INSERT OR IGNORE INTO subagents (id, thread_id, turn_number, harness_session_id, title, state, error, created_at, ended_at, seq) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                            params![
                                sub_id,
                                thread_id,
                                turn_number,
                                sub.harness_session_id,
                                safe_sub_title.as_ref(),
                                sub.state,
                                safe_sub_error.as_deref(),
                                created_at,
                                turn_time,
                                sub_seq,
                            ],
                        )
                        .map_err(|e| format!("could not insert imported subagent: {e}"))?;
                    if inserted > 0
                        && let Some(prompt) = sub.prompt.as_deref().filter(|p| !p.is_empty())
                    {
                        let safe_prompt = super::strip_base64_png_payloads(prompt);
                        self.conn
                            .execute(
                                "INSERT INTO subagent_messages (subagent_id, role, text, seq) VALUES (?1, 'prompt', ?2, 1)",
                                params![sub_id, safe_prompt.as_ref()],
                            )
                            .map_err(|e| format!("could not insert imported subagent prompt: {e}"))?;
                    }
                }
            }

            let new_title = history
                .title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .or_else(|| {
                    (cur_title.trim().is_empty() || cur_title == "Thread")
                        .then_some(fallback_title)
                        .flatten()
                })
                .map(|t| super::strip_base64_png_payloads(t).into_owned());
            self.conn
                .execute(
                    "UPDATE threads \
                     SET needs_history = 0, \
                         title = CASE WHEN title_by IN ('model', 'person') THEN title ELSE COALESCE(?1, title) END, \
                         model = COALESCE(model, ?2), \
                         effort = COALESCE(effort, ?3), \
                         updated_at = MAX(updated_at, ?4) \
                     WHERE id = ?5",
                    params![
                        new_title.as_deref(),
                        history.model.as_deref(),
                        history.effort.as_deref(),
                        now.min(turn_time.max(created_at)),
                        thread_id,
                    ],
                )
                .map_err(|e| format!("could not finalize imported thread: {e}"))?;
            Ok(())
        })
    }

    pub fn set_thread_mode(&self, thread_id: &str, mode: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET mode = ?1, updated_at = ?2 WHERE id = ?3",
                params![mode, now, thread_id],
            )
            .map_err(|e| format!("could not update thread mode: {e}"))?;
        Ok(())
    }

    pub fn set_thread_model(&self, thread_id: &str, model: &str, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET model = ?1, updated_at = ?2 WHERE id = ?3",
                params![model, now, thread_id],
            )
            .map_err(|e| format!("could not update thread model: {e}"))?;
        Ok(())
    }

    /// Saves a thread's effort, or that it has none.
    pub fn set_thread_effort(&self, thread_id: &str, effort: Option<&str>, now: i64) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET effort = ?1, updated_at = ?2 WHERE id = ?3",
                params![effort, now, thread_id],
            )
            .map_err(|e| format!("could not update thread effort: {e}"))?;
        Ok(())
    }

    /// Records the session the harness gave a thread. A session is one
    /// thread's alone within its harness instance, so any other thread in the
    /// same instance on this ID loses it: that harness has given the ID out
    /// again, and what it now holds under it is this thread's. Other instances
    /// may independently use the same session ID without colliding.
    pub fn set_harness_session_id(&self, thread_id: &str, session_id: &str) -> Result<(), String> {
        let both = self
            .conn
            .unchecked_transaction()
            .map_err(|e| format!("could not store harness session id: {e}"))?;
        let instance_id = self.thread_instance_scope(thread_id)?;
        self.conn
            .execute(
                "UPDATE threads SET harness_session_id = '' \
                 WHERE harness_session_id = ?1 AND COALESCE(harness_instance, ?3) = ?2 AND id <> ?4",
                params![session_id, instance_id, OPENCODE_INSTANCE_ID, thread_id],
            )
            .map_err(|e| format!("could not store harness session id: {e}"))?;
        // Clear prior ignored/retired entries for reassigned session IDs so old thread deletes cannot delete live sessions.
        self.conn
            .execute(
                "DELETE FROM ignored_sessions WHERE harness_instance = ?1 AND harness_session_id = ?2",
                params![instance_id, session_id],
            )
            .map_err(|e| format!("could not store harness session id: {e}"))?;
        // Mark replaced session IDs ignored so discovery never re-imports them as new threads.
        self.conn
            .execute(
                "INSERT OR IGNORE INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at)
                 SELECT COALESCE(harness_instance, ?3), harness_session_id, 'replaced', strftime('%s', 'now') FROM threads
                 WHERE id = ?1 AND harness_session_id IS NOT NULL AND harness_session_id NOT IN ('', ?2)",
                params![thread_id, session_id, OPENCODE_INSTANCE_ID],
            )
            .map_err(|e| format!("could not store harness session id: {e}"))?;
        self.conn
            .execute(
                "UPDATE threads SET harness_session_id = ?1 WHERE id = ?2",
                params![session_id, thread_id],
            )
            .map_err(|e| format!("could not store harness session id: {e}"))?;
        both.commit()
            .map_err(|e| format!("could not store harness session id: {e}"))
    }

    /// Gives a thread the title `by` wrote, and says whether it took it. A
    /// harness's title for its session never replaces one a Model or the
    /// person wrote. Only a harness's title is activity of the thread: one
    /// the person or a Model wrote leaves the thread where it is in the list.
    pub fn set_thread_title(&self, thread_id: &str, title: &str, by: TitleBy, now: i64) -> Result<bool, String> {
        let safe_title = super::strip_base64_png_payloads(title);
        let changed = match by {
            TitleBy::Harness => self.conn.execute(
                "UPDATE threads SET title = ?1, title_by = 'harness', updated_at = ?2 \
                 WHERE id = ?3 AND COALESCE(title_by, 'harness') = 'harness'",
                params![safe_title.as_ref(), now, thread_id],
            ),
            TitleBy::Model | TitleBy::Person => self.conn.execute(
                "UPDATE threads SET title = ?1, title_by = ?2 WHERE id = ?3",
                params![safe_title.as_ref(), by.as_str(), thread_id],
            ),
        }
        .map_err(|e| format!("could not update thread title: {e}"))?;
        Ok(changed > 0)
    }

    /// A thread's title and who wrote it.
    pub fn thread_title(&self, thread_id: &str) -> Result<Option<(String, Option<TitleBy>)>, String> {
        self.conn
            .query_row(
                "SELECT title, title_by FROM threads WHERE id = ?1",
                params![thread_id],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()
            .map(|row| row.map(|(title, by)| (title, TitleBy::from_column(by.as_deref()))))
            .map_err(|e| format!("could not read thread title: {e}"))
    }

    /// Marks a thread unread, or read, and says whether that changed it.
    pub fn set_thread_unread(&self, thread_id: &str, unread: bool) -> Result<bool, String> {
        let changed = self
            .conn
            .execute(
                "UPDATE threads SET unread = ?2 WHERE id = ?1 AND unread <> ?2",
                params![thread_id, unread],
            )
            .map_err(|e| format!("could not mark the thread read or unread: {e}"))?;
        Ok(changed > 0)
    }

    pub fn list_threads(&self) -> Result<Vec<ThreadSummary>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT t.id, t.title, t.cwd, t.model, t.created_at, t.updated_at, \
                        (SELECT COUNT(*) FROM turns WHERE thread_id = t.id), \
                        (SELECT state FROM turns WHERE thread_id = t.id ORDER BY turn_number DESC LIMIT 1), \
                        EXISTS (SELECT 1 FROM requests WHERE thread_id = t.id AND state = 'waiting'), \
                        t.mode, t.archived, t.effort, \
                        EXISTS (SELECT 1 FROM subagents WHERE thread_id = t.id AND state = 'working'), \
                        (SELECT COUNT(*) FROM subagents WHERE thread_id = t.id), \
                        t.harness_instance, t.harness_name, t.unread \
                 FROM threads t \
                 ORDER BY t.updated_at DESC, t.rowid DESC",
            )
            .map_err(|e| format!("could not prepare thread list query: {e}"))?;
        let rows = stmt
            .query_map([], |r| {
                let turn_state = r
                    .get::<_, Option<String>>(7)?
                    .map_or(ThreadState::Idle, ThreadState::from);
                let subagent_working: bool = r.get(12)?;
                let working = turn_state == ThreadState::Working || subagent_working;
                let state = if working { ThreadState::Working } else { turn_state };
                Ok(ThreadSummary {
                    archived: r.get(10)?,
                    id: r.get(0)?,
                    title: r.get(1)?,
                    cwd: r.get(2)?,
                    harness_instance: r.get(14)?,
                    harness_name: r.get(15)?,
                    model: r.get(3)?,
                    effort: r.get(11)?,
                    started: r.get(4)?,
                    updated: r.get(5)?,
                    turns: r.get::<_, i64>(6)? as u64,
                    state,
                    working,
                    waiting: r.get(8)?,
                    mode: r
                        .get::<_, Option<String>>(9)?
                        .unwrap_or_else(|| STARTING_MODE.to_string()),
                    subagents: r.get::<_, i64>(13)? as u64,
                    unread: r.get(16)?,
                })
            })
            .map_err(|e| format!("could not query threads: {e}"))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| format!("could not read thread row: {e}"))?);
        }
        Ok(out)
    }

    pub fn archive_thread(&self, thread: &str, archived: bool) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE threads SET archived = ?2 WHERE id = ?1",
                params![thread, archived],
            )
            .map_err(|e| format!("could not archive thread: {e}"))?;
        Ok(())
    }

    /// Returns `true` if `thread` is archived or no longer exists.
    pub fn is_thread_archived(&self, thread: &str) -> Result<bool, String> {
        let archived: Option<bool> = self
            .conn
            .query_row("SELECT archived FROM threads WHERE id = ?1", params![thread], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|e| format!("could not read archived state: {e}"))?;
        Ok(archived.unwrap_or(true))
    }

    /// Deletes a thread, and remembers its harness session and its
    /// subagents' sessions as deleted in the same transaction, so a listing
    /// of the harness's sessions taken before the delete never brings them
    /// back as threads.
    pub fn delete_thread(&self, thread: &str, now: i64) -> Result<(), String> {
        self.all_or_none("delete thread", || {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO ignored_sessions (harness_instance, harness_session_id, reason, created_at)
                     SELECT COALESCE(harness_instance, ?3), harness_session_id, 'deleted', ?2 FROM threads
                     WHERE id = ?1 AND harness_session_id IS NOT NULL AND harness_session_id <> ''
                     UNION
                     SELECT COALESCE(t.harness_instance, ?3), s.harness_session_id, 'deleted', ?2
                     FROM subagents s JOIN threads t ON t.id = s.thread_id
                     WHERE s.thread_id = ?1 AND s.harness_session_id <> ''",
                    params![thread, now, OPENCODE_INSTANCE_ID],
                )
                .map_err(|e| format!("could not delete thread: {e}"))?;
            self.conn
                .execute(
                    "UPDATE ignored_sessions SET reason = 'deleted', thread_id = NULL WHERE thread_id = ?1",
                    params![thread],
                )
                .map_err(|e| format!("could not delete thread: {e}"))?;
            self.conn
                .execute("DELETE FROM threads WHERE id = ?1", params![thread])
                .map_err(|e| format!("could not delete thread: {e}"))?;
            Ok(())
        })
    }

    pub fn get_thread(&self, thread_id: &str) -> Result<Option<ThreadRecord>, String> {
        type Row = (
            String,
            String,
            String,
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
            i64,
            i64,
            Option<String>,
        );
        let row: Option<Row> = self
            .conn
            .query_row(
                "SELECT id, title, cwd, harness_instance, harness_name, model, mode, created_at, updated_at, effort FROM threads WHERE id = ?1",
                params![thread_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                        r.get(8)?,
                        r.get(9)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query thread: {e}"))?;
        let Some((id, title, cwd, harness_instance, harness_name, model, mode, started, updated, effort)) = row else {
            return Ok(None);
        };

        let mut turn_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, message, context, shares, answer, state, error, mode, created_at, ended_at, origin, images, documents \
                 FROM turns WHERE thread_id = ?1 ORDER BY turn_number ASC",
            )
            .map_err(|e| format!("could not prepare turns query: {e}"))?;
        let turn_rows = turn_stmt
            .query_map(params![thread_id], |r| {
                let raw_context: Option<String> = r.get(2)?;
                let context = raw_context.and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok());
                let raw_shares: Option<String> = r.get(3)?;
                let shares = raw_shares
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                let raw_images: Option<String> = r.get(11)?;
                let images = raw_images
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                let raw_documents: Option<String> = r.get(12)?;
                let documents = raw_documents
                    .and_then(|s| serde_json::from_str(&s).ok())
                    .unwrap_or_default();
                Ok(TurnRecord {
                    turn: r.get::<_, i64>(0)? as u64,
                    message: r.get(1)?,
                    context,
                    shares,
                    images,
                    documents,
                    answer: r.get(4)?,
                    state: TurnState::from(r.get::<_, String>(5)?),
                    error: r.get(6)?,
                    mode: r.get(7)?,
                    started: r.get(8)?,
                    ended: r.get(9)?,
                    origin: r.get::<_, Option<String>>(10)?.map(TurnOrigin::from),
                    acts: Vec::new(),
                    requests: Vec::new(),
                    share_requests: Vec::new(),
                    notes: Vec::new(),
                    subagents: Vec::new(),
                    steered: Vec::new(),
                    queued: Vec::new(),
                })
            })
            .map_err(|e| format!("could not query turns: {e}"))?;
        let mut turns = Vec::new();
        for row in turn_rows {
            turns.push(row.map_err(|e| format!("could not read turn row: {e}"))?);
        }

        let mut act_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, kind, title, state, detail, at \
                 FROM acts WHERE thread_id = ?1 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare acts query: {e}"))?;
        let act_rows = act_stmt
            .query_map(params![thread_id], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    ActRecord {
                        id: r.get(1)?,
                        kind: r.get(2)?,
                        title: r.get(3)?,
                        state: ActState::from(r.get::<_, String>(4)?),
                        detail: r.get(5)?,
                        at: r.get::<_, Option<i64>>(6)?.map(|at| at as u64),
                    },
                ))
            })
            .map_err(|e| format!("could not query acts: {e}"))?;
        for row in act_rows {
            let (turn_number, act) = row.map_err(|e| format!("could not read act row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.acts.push(act);
            }
        }

        for (turn_number, request) in self.requests_of(thread_id, None)? {
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.requests.push(request);
            }
        }

        let mut note_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, plain_text \
                 FROM notes WHERE thread_id = ?1 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare notes query: {e}"))?;
        let note_rows = note_stmt
            .query_map(params![thread_id], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    NoteRecord {
                        id: r.get(1)?,
                        text: r.get(2)?,
                    },
                ))
            })
            .map_err(|e| format!("could not query notes: {e}"))?;
        for row in note_rows {
            let (turn_number, note) = row.map_err(|e| format!("could not read note row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.notes.push(note);
            }
        }

        let mut sub_stmt = self
            .conn
            .prepare(
                "SELECT turn_number, id, title, state, error, created_at, ended_at \
                 FROM subagents WHERE thread_id = ?1 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare subagents query: {e}"))?;
        let sub_rows = sub_stmt
            .query_map(params![thread_id], |r| {
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    SubagentRecord {
                        id: r.get(1)?,
                        title: r.get(2)?,
                        state: SubagentState::from(r.get::<_, String>(3)?),
                        error: r.get(4)?,
                        started: r.get(5)?,
                        ended: r.get(6)?,
                        messages: Vec::new(),
                        acts: Vec::new(),
                    },
                ))
            })
            .map_err(|e| format!("could not query subagents: {e}"))?;
        for row in sub_rows {
            let (turn_number, mut sub) = row.map_err(|e| format!("could not read subagent row: {e}"))?;
            sub.messages = self.subagent_messages(&sub.id)?;
            sub.acts = self.subagent_acts(&sub.id)?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.subagents.push(sub);
            }
        }

        let mut steer_stmt = self
            .conn
            .prepare("SELECT turn_number, text, context, shares, at, images, documents FROM steers WHERE thread_id = ?1 ORDER BY id ASC")
            .map_err(|e| format!("could not prepare steers query: {e}"))?;
        let steer_rows = steer_stmt
            .query_map(params![thread_id], |r| {
                let raw_context: Option<String> = r.get(2)?;
                let raw_shares: Option<String> = r.get(3)?;
                let raw_images: Option<String> = r.get(5)?;
                let raw_documents: Option<String> = r.get(6)?;
                Ok((
                    r.get::<_, i64>(0)? as u64,
                    SteerRecord {
                        text: r.get(1)?,
                        context: raw_context.and_then(|s| serde_json::from_str(&s).ok()),
                        shares: raw_shares
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        images: raw_images
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        documents: raw_documents
                            .and_then(|s| serde_json::from_str(&s).ok())
                            .unwrap_or_default(),
                        at: r.get::<_, i64>(4)? as u64,
                    },
                ))
            })
            .map_err(|e| format!("could not query steers: {e}"))?;
        for row in steer_rows {
            let (turn_number, steer) = row.map_err(|e| format!("could not read steer row: {e}"))?;
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.steered.push(steer);
            }
        }

        for (turn_number, queued) in self.queued_of(thread_id, true)? {
            if let Some(turn) = turns.iter_mut().find(|t| t.turn == turn_number) {
                turn.queued.push(queued);
            }
        }

        let working = turns.last().is_some_and(|t| t.state == TurnState::Working)
            || turns
                .iter()
                .any(|t| t.subagents.iter().any(|s| s.state == SubagentState::Working));
        Ok(Some(ThreadRecord {
            id,
            title,
            cwd,
            harness_instance,
            harness_name,
            model,
            effort,
            mode: mode.unwrap_or_else(|| STARTING_MODE.to_string()),
            started,
            updated,
            working,
            turns,
        }))
    }
}
