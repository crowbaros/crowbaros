//! Subagent records, messages, and acts.

use super::Store;
use super::records::*;
use super::turns::ANSWER_BREAK;
use crate::sys;
use rusqlite::{OptionalExtension, params};

/// A subagent's act as the record has it: its ID, its kind, title, state,
/// and detail, and where in what the subagent answered it falls.
type ExistingSubagentAct = (String, String, String, String, Option<String>, Option<u64>);

impl Store {
    pub(super) fn subagent_messages(&self, subagent_id: &str) -> Result<Vec<SubagentMessageRecord>, String> {
        let mut stmt = self
            .conn
            .prepare("SELECT role, text FROM subagent_messages WHERE subagent_id = ?1 ORDER BY seq ASC")
            .map_err(|e| format!("could not prepare subagent messages query: {e}"))?;
        let rows = stmt
            .query_map(params![subagent_id], |r| {
                Ok(SubagentMessageRecord {
                    role: r.get(0)?,
                    text: r.get(1)?,
                })
            })
            .map_err(|e| format!("could not query subagent messages: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read subagent message row: {e}"))
    }

    pub(super) fn subagent_acts(&self, subagent_id: &str) -> Result<Vec<ActRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id, kind, title, state, detail, at FROM subagent_acts WHERE subagent_id = ?1 ORDER BY seq ASC",
            )
            .map_err(|e| format!("could not prepare subagent acts query: {e}"))?;
        let rows = stmt
            .query_map(params![subagent_id], |r| {
                Ok(ActRecord {
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    state: r.get(3)?,
                    detail: r.get(4)?,
                    at: r.get::<_, Option<i64>>(5)?.map(|at| at as u64),
                })
            })
            .map_err(|e| format!("could not query subagent acts: {e}"))?;
        rows.collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read subagent act row: {e}"))
    }

    /// Inserts or updates a subagent owned by `patch.thread_id` and returns
    /// `(recorded_turn, SubagentRecord)` with Lever's own `sub-...` ID.
    /// A subagent's title, state, and error as the record has them, if it
    /// has the subagent.
    pub fn subagent_summary(
        &self,
        thread_id: &str,
        harness_session_id: &str,
    ) -> Result<Option<(String, String, Option<String>)>, String> {
        self.conn
            .query_row(
                "SELECT title, state, error FROM subagents WHERE thread_id = ?1 AND harness_session_id = ?2",
                params![thread_id, harness_session_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("could not query subagent: {e}"))
    }

    /// Returns the turn number a recorded subagent belongs to, if known.
    pub fn subagent_turn(&self, thread_id: &str, harness_session_id: &str) -> Result<Option<u64>, String> {
        self.conn
            .query_row(
                "SELECT turn_number FROM subagents WHERE thread_id = ?1 AND harness_session_id = ?2",
                params![thread_id, harness_session_id],
                |r| Ok(r.get::<_, i64>(0)? as u64),
            )
            .optional()
            .map_err(|e| format!("could not query subagent turn: {e}"))
    }

    pub fn upsert_subagent(&self, patch: &SubagentPatch<'_>, now: i64) -> Result<(u64, SubagentRecord), String> {
        // All of it, or none: the record never holds half a change.
        self.all_or_none("keep a subagent", || self.upsert_subagent_unguarded(patch, now))
    }

    fn upsert_subagent_unguarded(&self, patch: &SubagentPatch<'_>, now: i64) -> Result<(u64, SubagentRecord), String> {
        type Row = (String, u64, String, String, Option<String>, i64, Option<i64>);
        let existing: Option<Row> = self
            .conn
            .query_row(
                "SELECT id, turn_number, title, state, error, created_at, ended_at \
                 FROM subagents WHERE thread_id = ?1 AND harness_session_id = ?2",
                params![patch.thread_id, patch.harness_session_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query subagent: {e}"))?;

        let (turn_number, record) = if let Some((
            id,
            orig_turn,
            cur_title,
            cur_state,
            cur_error,
            created_at,
            cur_ended,
        )) = existing
        {
            let new_title = patch
                .title
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|t| super::strip_base64_png_payloads(t).into_owned())
                .unwrap_or(cur_title);
            let new_state = patch.state.map(str::to_string).unwrap_or(cur_state);
            let new_error = if new_state == "working" {
                None
            } else {
                patch
                    .error
                    .map(|e| super::strip_base64_png_payloads(e).into_owned())
                    .or(cur_error)
            };
            let new_ended = if new_state == "working" {
                None
            } else if patch.state.is_some() {
                Some(cur_ended.unwrap_or(now))
            } else {
                cur_ended
            };
            self.conn
                .execute(
                    "UPDATE subagents SET title = ?1, state = ?2, error = ?3, ended_at = ?4 WHERE id = ?5",
                    params![new_title, new_state, new_error, new_ended, id],
                )
                .map_err(|e| format!("could not update subagent: {e}"))?;
            (
                orig_turn,
                SubagentRecord {
                    id,
                    title: new_title,
                    state: new_state,
                    error: new_error,
                    started: created_at,
                    ended: new_ended,
                    messages: Vec::new(),
                    acts: Vec::new(),
                },
            )
        } else {
            let seq: i64 = self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM subagents WHERE thread_id = ?1",
                    params![patch.thread_id],
                    |r| r.get(0),
                )
                .map_err(|e| format!("could not compute subagent sequence: {e}"))?;
            let id = format!("sub-{}", sys::random_hex(6));
            let title = patch
                .title
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|t| super::strip_base64_png_payloads(t).into_owned())
                .unwrap_or_else(|| "Subagent".to_string());
            let state = patch.state.unwrap_or("working").to_string();
            let error = patch.error.map(|e| super::strip_base64_png_payloads(e).into_owned());
            let ended = (state != "working").then_some(now);
            self.conn
                    .execute(
                        "INSERT INTO subagents (id, thread_id, turn_number, harness_session_id, title, state, error, created_at, ended_at, seq) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                        params![
                            id,
                            patch.thread_id,
                            patch.turn_number as i64,
                            patch.harness_session_id,
                            title,
                            state,
                            error,
                            now,
                            ended,
                            seq
                        ],
                    )
                    .map_err(|e| format!("could not insert subagent: {e}"))?;
            (
                patch.turn_number,
                SubagentRecord {
                    id,
                    title,
                    state,
                    error,
                    started: now,
                    ended,
                    messages: Vec::new(),
                    acts: Vec::new(),
                },
            )
        };

        self.touch_thread(patch.thread_id, now)?;
        Ok((turn_number, record))
    }

    /// Marks a subagent as ended with `state` and optional `error`.
    pub fn finish_subagent(
        &self,
        thread_id: &str,
        subagent_id: &str,
        state: &str,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        // All of it, or none: the record never holds half a change.
        self.all_or_none("end a subagent", || {
            self.finish_subagent_unguarded(thread_id, subagent_id, state, error, now)
        })
    }

    fn finish_subagent_unguarded(
        &self,
        thread_id: &str,
        subagent_id: &str,
        state: &str,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        let safe_error = error.map(|e| super::strip_base64_png_payloads(e).into_owned());
        self.conn
            .execute(
                "UPDATE subagents SET state = ?1, error = COALESCE(?2, error), ended_at = COALESCE(ended_at, ?3) \
                 WHERE id = ?4",
                params![state, safe_error.as_deref(), now, subagent_id],
            )
            .map_err(|e| format!("could not finish subagent: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(())
    }

    /// Appends text to a subagent's messages. Consecutive chunks of the same
    /// role join into one message, except a `prompt` that repeats the newest
    /// prompt verbatim is skipped. Returns what it put before the text when
    /// it stored it, and `None` when it stored nothing. Words the subagent
    /// says after an act of its own begin a paragraph, as the Agent's do in
    /// a turn's answer: the break is given back for who watches to add.
    pub fn append_subagent_message(
        &self,
        thread_id: &str,
        subagent_id: &str,
        role: &str,
        text: &str,
        now: i64,
    ) -> Result<Option<&'static str>, String> {
        // All of it, or none: the record never holds half a change.
        self.all_or_none("keep a subagent's message", || {
            self.append_subagent_message_unguarded(thread_id, subagent_id, role, text, now)
        })
    }

    fn append_subagent_message_unguarded(
        &self,
        thread_id: &str,
        subagent_id: &str,
        role: &str,
        text: &str,
        now: i64,
    ) -> Result<Option<&'static str>, String> {
        if text.is_empty() {
            return Ok(None);
        }
        let last: Option<(i64, String, String)> = self
            .conn
            .query_row(
                "SELECT id, role, text FROM subagent_messages WHERE subagent_id = ?1 ORDER BY seq DESC LIMIT 1",
                params![subagent_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()
            .map_err(|e| format!("could not query last subagent message: {e}"))?;

        let safe_text = super::strip_base64_png_payloads(text);
        let text = safe_text.as_ref();
        if let Some((row_id, last_role, last_text)) = &last
            && last_role == role
        {
            if role == "prompt" && last_text.trim() == text.trim() {
                return Ok(None);
            }
            let follows_act = role != "prompt"
                && !last_text.is_empty()
                && !last_text.ends_with(ANSWER_BREAK)
                && !text.starts_with(ANSWER_BREAK)
                && self
                    .conn
                    .query_row(
                        "SELECT EXISTS (SELECT 1 FROM subagent_acts WHERE subagent_id = ?1 AND at = ?2)",
                        params![subagent_id, self.subagent_answered(subagent_id)?],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(|e| format!("could not read where the subagent's answer stands: {e}"))?;
            let lead = if follows_act { ANSWER_BREAK } else { "" };
            self.conn
                .execute(
                    "UPDATE subagent_messages SET text = text || ?1 || ?2 WHERE id = ?3",
                    params![lead, text, row_id],
                )
                .map_err(|e| format!("could not append subagent message: {e}"))?;
            self.touch_thread(thread_id, now)?;
            return Ok(Some(lead));
        }
        let seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM subagent_messages WHERE subagent_id = ?1",
                params![subagent_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute subagent message sequence: {e}"))?;
        self.conn
            .execute(
                "INSERT INTO subagent_messages (subagent_id, role, text, seq) VALUES (?1, ?2, ?3, ?4)",
                params![subagent_id, role, text, seq],
            )
            .map_err(|e| format!("could not insert subagent message: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(Some(""))
    }

    /// How much a subagent has answered, in bytes, over all its messages
    /// that are no prompt: where its next act falls.
    fn subagent_answered(&self, subagent_id: &str) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(length(CAST(text AS BLOB))), 0) FROM subagent_messages \
                 WHERE subagent_id = ?1 AND role != 'prompt'",
                params![subagent_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not read where the subagent's answer stands: {e}"))
    }

    /// Inserts or updates an act belonging to a subagent, returning Lever's
    /// own act ID (`act-...`).
    pub fn upsert_subagent_act(&self, patch: &SubagentActPatch<'_>, now: i64) -> Result<ActRecord, String> {
        // All of it, or none: the record never holds half a change.
        self.all_or_none("keep a subagent's act", || {
            self.upsert_subagent_act_unguarded(patch, now)
        })
    }

    fn upsert_subagent_act_unguarded(&self, patch: &SubagentActPatch<'_>, now: i64) -> Result<ActRecord, String> {
        let existing: Option<ExistingSubagentAct> = self
            .conn
            .query_row(
                "SELECT id, kind, title, state, detail, at FROM subagent_acts \
                 WHERE subagent_id = ?1 AND harness_call_id = ?2",
                params![patch.subagent_id, patch.harness_call_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get::<_, Option<i64>>(5)?.map(|at| at as u64),
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query subagent act: {e}"))?;

        let safe_detail = super::sanitize_act_detail_for_storage(patch.detail);
        let safe_title = patch.title.map(|t| super::strip_base64_png_payloads(t).into_owned());
        let redact_existing = patch.detail.is_some_and(super::contains_base64_png_payload);
        let record = if let Some((id, cur_kind, cur_title, cur_state, cur_detail, at)) = existing {
            let new_kind = patch.kind.map(str::to_string).unwrap_or(cur_kind);
            let new_title = safe_title.unwrap_or(cur_title);
            let new_state = patch.state.map(str::to_string).unwrap_or(cur_state);
            let new_detail = if patch.replace_detail || redact_existing {
                safe_detail
            } else {
                safe_detail.or(cur_detail)
            };
            self.conn
                .execute(
                    "UPDATE subagent_acts SET kind = ?1, title = ?2, state = ?3, detail = ?4 WHERE id = ?5",
                    params![new_kind, new_title, new_state, new_detail, id],
                )
                .map_err(|e| format!("could not update subagent act: {e}"))?;
            ActRecord {
                id,
                kind: new_kind,
                title: new_title,
                state: new_state,
                detail: new_detail,
                at,
            }
        } else {
            let seq: i64 = self
                .conn
                .query_row(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM subagent_acts WHERE subagent_id = ?1",
                    params![patch.subagent_id],
                    |r| r.get(0),
                )
                .map_err(|e| format!("could not compute subagent act sequence: {e}"))?;
            let id = format!("act-{}", sys::random_hex(6));
            let new_kind = patch.kind.unwrap_or("other").to_string();
            let new_title = safe_title.unwrap_or_else(|| "Act".to_string());
            let new_state = patch.state.unwrap_or("pending").to_string();
            let new_detail = safe_detail;
            // The act falls where the subagent's answer has come to.
            let at = self.subagent_answered(patch.subagent_id)?;
            self.conn
                .execute(
                    "INSERT INTO subagent_acts (id, subagent_id, thread_id, harness_call_id, kind, title, state, detail, seq, at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                    params![
                        id,
                        patch.subagent_id,
                        patch.thread_id,
                        patch.harness_call_id,
                        new_kind,
                        new_title,
                        new_state,
                        new_detail,
                        seq,
                        at
                    ],
                )
                .map_err(|e| format!("could not insert subagent act: {e}"))?;
            ActRecord {
                id,
                kind: new_kind,
                title: new_title,
                state: new_state,
                detail: new_detail,
                at: Some(at as u64),
            }
        };

        self.touch_thread(patch.thread_id, now)?;
        Ok(record)
    }
}
