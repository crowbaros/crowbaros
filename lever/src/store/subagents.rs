//! Subagent records, messages, and acts.

use super::Store;
use super::records::*;
use super::turns::{ANSWER_BREAK, ActOwner};
use crate::sys;
use crowbar_protocol::lever::{ActState, SubagentState};
use rusqlite::{OptionalExtension, params};

pub(super) const MESSAGES: &str = "SELECT role, text, IIF(role = 'prompt' AND seq = 1, MIN(place, 0), place) \
     FROM subagent_messages WHERE subagent_id = ?1 ORDER BY seq ASC";
pub(super) const LAST_MESSAGE: &str = "SELECT id, role, text, IIF(role = 'prompt' AND seq = 1, MIN(place, 0), place) \
     FROM subagent_messages WHERE subagent_id = ?1 ORDER BY seq DESC LIMIT 1";

/// A subagent's act as the record has it: its ID, its kind, title, state,
/// and detail, and where in what the subagent answered it falls.
type ExistingSubagentAct = (
    String,
    String,
    String,
    ActState,
    Option<String>,
    Option<u64>,
    Option<u64>,
);

impl Store {
    pub(super) fn subagent_messages(&self, subagent_id: &str) -> Result<Vec<SubagentMessageRecord>, String> {
        let mut stmt = self
            .conn
            .prepare(MESSAGES)
            .map_err(|e| format!("could not prepare subagent messages query: {e}"))?;
        let rows = stmt
            .query_map(params![subagent_id], |r| {
                Ok(SubagentMessageRecord {
                    role: r.get(0)?,
                    text: r.get(1)?,
                    seq: r.get::<_, Option<i64>>(2)?.map(|place| place as u64),
                    videos: Vec::new(),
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
                "SELECT a.id, a.kind, a.title, a.state,
                        CASE WHEN a.kind='generate_image' AND a.state='done' THEN NULL ELSE a.detail END, a.at, a.seq,
                        g.id, g.mime_type, g.width, g.height, g.provider, g.harness, g.model, g.thread_id, g.thumbnail_sha256
                 FROM subagent_acts a LEFT JOIN generated_images g ON g.subagent_act_id = a.id
                 WHERE a.subagent_id = ?1 ORDER BY a.seq ASC",
            )
            .map_err(|e| format!("could not prepare subagent acts query: {e}"))?;
        let rows = stmt
            .query_map(params![subagent_id], |r| {
                Ok(ActRecord {
                    generated_image: super::generated_image(self, r, 7)?,
                    viewed_images: Vec::new(),
                    id: r.get(0)?,
                    kind: r.get(1)?,
                    title: r.get(2)?,
                    state: ActState::from(r.get::<_, String>(3)?),
                    detail: r.get(4)?,
                    at: r.get::<_, Option<i64>>(5)?.map(|at| at as u64),
                    seq: r.get::<_, Option<i64>>(6)?.map(|seq| seq as u64),
                })
            })
            .map_err(|e| format!("could not query subagent acts: {e}"))?;
        let mut acts = rows
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| format!("could not read subagent act row: {e}"))?;
        self.attach_subagent_viewed_images(subagent_id, &mut acts)?;
        Ok(acts)
    }

    pub(crate) fn subagent_summary(
        &self,
        thread_id: &str,
        harness_session_id: &str,
    ) -> Result<Option<SubagentSummary>, String> {
        self.conn
            .query_row(
                "SELECT id, title, state, error FROM subagents WHERE thread_id = ?1 AND harness_session_id = ?2 ORDER BY seq DESC LIMIT 1",
                params![thread_id, harness_session_id],
                |r| Ok(SubagentSummary {
                    id: r.get(0)?,
                    title: r.get(1)?,
                    state: SubagentState::from(r.get::<_, String>(2)?),
                    error: r.get(3)?,
                }),
            )
            .optional()
            .map_err(|e| format!("could not query subagent: {e}"))
    }

    pub(crate) fn subagent_at_turn(&self, thread: &str, session: &str, turn: u64) -> Result<Option<String>, String> {
        self.conn.query_row(
            "SELECT id FROM subagents WHERE thread_id=?1 AND harness_session_id=?2 AND turn_number=?3 ORDER BY seq DESC LIMIT 1",
            params![thread,session,turn as i64],|row|row.get(0),
        ).optional().map_err(|e|format!("could not find subagent on turn: {e}"))
    }

    /// Returns the turn number a recorded subagent belongs to, if known.
    pub fn subagent_turn(&self, thread_id: &str, harness_session_id: &str) -> Result<Option<u64>, String> {
        self.conn
            .query_row(
                "SELECT turn_number FROM subagents WHERE thread_id = ?1 AND harness_session_id = ?2 ORDER BY seq DESC LIMIT 1",
                params![thread_id, harness_session_id],
                |r| Ok(r.get::<_, i64>(0)? as u64),
            )
            .optional()
            .map_err(|e| format!("could not query subagent turn: {e}"))
    }

    pub(crate) fn identify_launch(
        &self,
        thread: &str,
        pending: u64,
        parent: Option<u64>,
        owner: Option<u64>,
        stopping: impl Fn(&str) -> bool,
    ) -> Result<Vec<(String, u64, SubagentRecord)>, String> {
        self.all_or_none("identify a helper's launcher", || {
            let mut stmt = self.conn.prepare_cached(
                "SELECT s.harness_session_id,s.turn_number,s.id,s.title,s.state,s.error,s.created_at,s.ended_at,s.seq,s.at,s.parent
                 FROM subagents s
                 WHERE s.thread_id=?1 AND s.pending_launch=?2 AND s.owner_turn IS NULL ORDER BY s.seq",
            ).map_err(|e| format!("could not look up pending helpers: {e}"))?;
            let rows = stmt.query_map(params![thread, pending as i64], |row| {
                let record = SubagentRecord {
                    parent: row.get(10)?,
                    controls: None,
                    id: row.get(2)?,
                    title: row.get(3)?,
                    state: SubagentState::from(row.get::<_, String>(4)?),
                    error: row.get(5)?,
                    started: row.get(6)?,
                    ended: row.get(7)?,
                    seq: row.get::<_, Option<i64>>(8)?.map(|v| v as u64),
                    at: row.get::<_, Option<i64>>(9)?.map(|v| v as u64),
                    messages: Vec::new(),
                    acts: Vec::new(),
                };
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64, record))
            }).map_err(|e| format!("could not list pending helpers: {e}"))?;
            let mut records = rows.collect::<Result<Vec<_>, _>>().map_err(|e| format!("could not read pending helpers: {e}"))?;
            for (_, turn, record) in &mut records {
                if let Some(next) = owner.filter(|next| next != turn) {
                    let at = self.save_answer_position(thread, next)?;
                    self.conn.execute(
                        "UPDATE subagents SET turn_number=?1,at=?2 WHERE id=?3",
                        params![next as i64, at as i64, record.id],
                    ).map_err(|e| format!("could not assign a helper: {e}"))?;
                    self.conn.execute(
                        "UPDATE requests SET turn_number=?1 WHERE thread_id=?2 AND subagent_id=?3",
                        params![next as i64, thread, record.id],
                    ).map_err(|e| format!("could not assign a helper's requests: {e}"))?;
                    record.at = Some(at);
                    *turn = next;
                }
                self.conn.execute(
                    "UPDATE subagents SET owner_turn=?1,pending_launch=?2 WHERE id=?3 AND owner_turn IS NULL",
                    params![owner.filter(|_| parent.is_none()).map(|n|n as i64), parent.map(|n|n as i64), record.id],
                ).map_err(|e| format!("could not record the sender of a helper: {e}"))?;
                if record.state == SubagentState::Working && stopping(&record.id) {
                    self.mark_subagent_stopping(&record.id, true)?;
                }
            }
            Ok(records)
        })
    }

    pub fn upsert_subagent(&self, patch: &SubagentPatch<'_>, now: i64) -> Result<(u64, SubagentRecord), String> {
        self.all_or_none("keep a subagent", || self.upsert_subagent_unguarded(patch, now))
    }

    pub(crate) fn upsert_stopping_subagent(
        &self,
        patch: &SubagentPatch<'_>,
        now: i64,
    ) -> Result<(u64, SubagentRecord), String> {
        self.all_or_none("keep a stopping subagent", || {
            let (turn, record) = self.upsert_subagent_unguarded(patch, now)?;
            if record.state == SubagentState::Working && turn == patch.turn_number {
                self.mark_subagent_stopping(&record.id, true)?;
            }
            Ok((turn, record))
        })
    }

    fn upsert_subagent_unguarded(&self, patch: &SubagentPatch<'_>, now: i64) -> Result<(u64, SubagentRecord), String> {
        type Row = (
            String,
            u64,
            String,
            SubagentState,
            Option<String>,
            i64,
            Option<i64>,
            Option<u64>,
            Option<u64>,
            Option<String>,
        );
        let call = match patch.origin {
            SubagentOrigin::Call(id) if !id.is_empty() => Some(id),
            _ => None,
        };
        let starts = matches!(patch.origin, SubagentOrigin::Launch | SubagentOrigin::Nested(_))
            && patch.state == Some(SubagentState::Working);
        let existing: Option<Row> = self
            .conn
            .query_row(
                "SELECT id, turn_number, title, state, error, created_at, ended_at, at, seq, parent \
                 FROM subagents WHERE id = COALESCE(
                     (SELECT s.id FROM subagents s JOIN subagent_acts a ON a.subagent_id=s.id
                      WHERE ?3 IS NOT NULL AND s.thread_id=?1 AND s.harness_session_id=?2 AND a.harness_call_id=?3
                      ORDER BY s.seq DESC LIMIT 1),
                     (SELECT id FROM subagents WHERE thread_id=?1 AND harness_session_id=?2 ORDER BY seq DESC LIMIT 1)
                 ) AND (NOT ?4 OR state='working' OR (state='done' AND owner_turn IS NOT NULL))",
                params![patch.thread_id, patch.harness_session_id, call, starts],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, i64>(1)? as u64,
                        r.get(2)?,
                        SubagentState::from(r.get::<_, String>(3)?),
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get::<_, Option<i64>>(7)?.map(|at| at as u64),
                        r.get::<_, Option<i64>>(8)?.map(|seq| seq as u64),
                        r.get(9)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query subagent: {e}"))?;

        let existing = existing.filter(|(_, turn, _, state, ..)| {
            *state == SubagentState::Working
                || match patch.origin {
                    SubagentOrigin::Pending(_) => false,
                    SubagentOrigin::Launch | SubagentOrigin::Nested(_) => *turn == patch.turn_number,
                    SubagentOrigin::Update | SubagentOrigin::Call(_) => true,
                }
        });
        let (turn_number, record) = if let Some((
            id,
            orig_turn,
            cur_title,
            cur_state,
            cur_error,
            created_at,
            cur_ended,
            at,
            seq,
            parent,
        )) = existing
        {
            let new_title = patch
                .title
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map_or(cur_title, |t| super::strip_base64_png_payloads(t).into_owned());
            let new_state = patch.state.clone().unwrap_or(cur_state);
            let new_error = if new_state == SubagentState::Working {
                None
            } else {
                patch
                    .error
                    .map(|e| super::strip_base64_png_payloads(e).into_owned())
                    .or(cur_error)
            };
            let new_ended = if new_state == SubagentState::Working {
                None
            } else if patch.state.is_some() {
                Some(cur_ended.unwrap_or(now))
            } else {
                cur_ended
            };
            self.conn
                .execute(
                    "UPDATE subagents SET title = ?1, state = ?2, error = ?3, ended_at = ?4 WHERE id = ?5",
                    params![new_title, new_state.as_str(), new_error, new_ended, id],
                )
                .map_err(|e| format!("could not update subagent: {e}"))?;
            (
                orig_turn,
                SubagentRecord {
                    parent,
                    controls: None,
                    id,
                    title: new_title,
                    state: new_state,
                    error: new_error,
                    started: created_at,
                    ended: new_ended,
                    at,
                    seq,
                    messages: Vec::new(),
                    acts: Vec::new(),
                },
            )
        } else {
            let seq = self.next_activity_seq(patch.thread_id)?;
            let at = self.save_answer_position(patch.thread_id, patch.turn_number)?;
            let id = format!("sub-{}", sys::random_hex(6));
            let title = patch.title.map(str::trim).filter(|s| !s.is_empty()).map_or_else(
                || "Subagent".to_string(),
                |t| super::strip_base64_png_payloads(t).into_owned(),
            );
            let state = patch.state.clone().unwrap_or(SubagentState::Working);
            let error = patch.error.map(|e| super::strip_base64_png_payloads(e).into_owned());
            let ended = (state != SubagentState::Working).then_some(now);
            let harness_instance = self.thread_instance_scope(patch.thread_id)?;
            let parent = match patch.origin {
                SubagentOrigin::Nested(id) => Some(id.to_owned()),
                _ => None,
            };
            let (owner, pending) = match patch.origin {
                SubagentOrigin::Pending(id) => (None, Some(id as i64)),
                _ => (Some(patch.turn_number as i64), None),
            };
            self.conn
                .execute(
                    "INSERT INTO subagents (id, thread_id, turn_number, harness_instance, harness_session_id, title, state, error, created_at, ended_at, seq, at, owner_turn, pending_launch, parent) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                    params![
                        id,
                        patch.thread_id,
                        patch.turn_number as i64,
                        harness_instance,
                        patch.harness_session_id,
                        title,
                        state.as_str(),
                        error,
                        now,
                        ended,
                        seq,
                        at as i64,
                        owner,
                        pending,
                        parent
                    ],
                )
                .map_err(|e| format!("could not insert subagent: {e}"))?;
            (
                patch.turn_number,
                SubagentRecord {
                    parent,
                    controls: None,
                    id,
                    title,
                    state,
                    error,
                    started: now,
                    ended,
                    at: Some(at),
                    seq: Some(seq as u64),
                    messages: Vec::new(),
                    acts: Vec::new(),
                },
            )
        };

        self.touch_thread(patch.thread_id, now)?;
        Ok((turn_number, record))
    }

    /// Records whether the person asked a working subagent to stop, so the
    /// Stop outlasts Lever. The mark goes when the subagent ends.
    pub(crate) fn mark_subagent_stopping(&self, subagent_id: &str, stopping: bool) -> Result<(), String> {
        let sql = if stopping {
            "INSERT OR IGNORE INTO meta (key, value)
             SELECT 'stopping_subagent:' || id, '1' FROM subagents WHERE id=?1 AND state='working'"
        } else {
            "DELETE FROM meta WHERE key = 'stopping_subagent:' || ?1"
        };
        self.conn
            .execute(sql, [subagent_id])
            .map(|_| ())
            .map_err(|e| format!("could not save a subagent's Stop: {e}"))
    }

    /// Marks a subagent as ended with `state` and optional `error`.
    pub fn finish_subagent(
        &self,
        thread_id: &str,
        subagent_id: &str,
        state: &SubagentState,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        self.all_or_none("end a subagent", || {
            self.finish_subagent_unguarded(thread_id, subagent_id, state, error, now)
        })
    }

    fn finish_subagent_unguarded(
        &self,
        thread_id: &str,
        subagent_id: &str,
        state: &SubagentState,
        error: Option<&str>,
        now: i64,
    ) -> Result<(), String> {
        let safe_error = error.map(|e| super::strip_base64_png_payloads(e).into_owned());
        self.conn
            .execute(
                "UPDATE subagents SET state = ?1, error = COALESCE(?2, error), ended_at = COALESCE(ended_at, ?3) \
                 WHERE id = ?4",
                params![state.as_str(), safe_error.as_deref(), now, subagent_id],
            )
            .map_err(|e| format!("could not finish subagent: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(())
    }

    /// Appends text to a subagent's messages. Consecutive chunks of the same
    /// role join into one message unless the text `begins` one, except a
    /// `prompt` that repeats the newest prompt verbatim is skipped. Returns
    /// what it put before the text and where the message begins when it
    /// stored it, and `None` when it stored nothing. Words the subagent
    /// says after an act of its own begin a paragraph, as the Agent's do in
    /// a turn's answer: the break is given back for who watches to add.
    pub fn append_subagent_message(
        &self,
        thread_id: &str,
        subagent_id: &str,
        role: &str,
        text: &str,
        begins: bool,
        now: i64,
    ) -> Result<Option<(&'static str, Option<u64>)>, String> {
        self.all_or_none("keep a subagent's message", || {
            self.append_subagent_message_unguarded(thread_id, subagent_id, role, text, begins, now)
        })
    }

    fn append_subagent_message_unguarded(
        &self,
        thread_id: &str,
        subagent_id: &str,
        role: &str,
        text: &str,
        begins: bool,
        now: i64,
    ) -> Result<Option<(&'static str, Option<u64>)>, String> {
        if text.is_empty() && !begins {
            return Ok(None);
        }
        let last: Option<(i64, String, String, Option<i64>)> = self
            .conn
            .query_row(LAST_MESSAGE, params![subagent_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()
            .map_err(|e| format!("could not query last subagent message: {e}"))?;

        let safe_text = super::strip_base64_png_payloads(text);
        let text = safe_text.as_ref();
        if let Some((row_id, last_role, last_text, place)) = &last
            && last_role == role
            && !begins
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
            return Ok(Some((lead, place.map(|place| place as u64))));
        }
        let seq: i64 = self
            .conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM subagent_messages WHERE subagent_id = ?1",
                params![subagent_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute subagent message sequence: {e}"))?;
        let starts = role == "prompt" && last.is_none();
        let place = self.next_subagent_place(subagent_id)? - i64::from(starts);
        self.conn
            .execute(
                "INSERT INTO subagent_messages (subagent_id, role, text, seq, place) VALUES (?1, ?2, ?3, ?4, ?5)",
                params![subagent_id, role, text, seq, place],
            )
            .map_err(|e| format!("could not insert subagent message: {e}"))?;
        self.touch_thread(thread_id, now)?;
        Ok(Some(("", Some(if starts { 0 } else { place as u64 }))))
    }

    fn next_subagent_place(&self, subagent_id: &str) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT MAX(
                     COALESCE((SELECT MAX(seq) FROM subagent_acts WHERE subagent_id = ?1), 0),
                     COALESCE((SELECT MAX(place) FROM subagent_messages WHERE subagent_id = ?1), 0)
                 ) + 1",
                params![subagent_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not compute a subagent's next place: {e}"))
    }

    pub(crate) fn subagent_acted_on_prompt(&self, subagent_id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT m.role = 'prompt' AND EXISTS (
                     SELECT 1 FROM subagent_acts a WHERE a.subagent_id = ?1 AND a.seq > m.place)
                 FROM subagent_messages m WHERE m.subagent_id = ?1 ORDER BY m.seq DESC LIMIT 1",
                params![subagent_id],
                |r| r.get(0),
            )
            .optional()
            .map(|acted| acted.unwrap_or(false))
            .map_err(|e| format!("could not look up what a subagent did: {e}"))
    }

    /// How much a subagent has answered, in bytes, over all its messages
    /// that are no prompt: where its next act falls.
    fn subagent_answered(&self, subagent_id: &str) -> Result<i64, String> {
        self.conn
            .query_row(
                "SELECT COALESCE(SUM(length(CAST(text AS BLOB))), 0) FROM subagent_messages \
                 WHERE subagent_id = ?1 AND role = 'answer'",
                params![subagent_id],
                |r| r.get(0),
            )
            .map_err(|e| format!("could not read where the subagent's answer stands: {e}"))
    }

    pub(crate) fn has_subagent_act(&self, subagent_id: &str, harness_call_id: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM subagent_acts WHERE subagent_id = ?1 AND harness_call_id = ?2)",
                params![subagent_id, harness_call_id],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not look up subagent act: {e}"))
    }

    /// Inserts or updates an act belonging to a subagent, returning Lever's
    /// own act ID (`act-...`).
    pub fn upsert_subagent_act(&self, patch: &SubagentActPatch<'_>, now: i64) -> Result<ActRecord, String> {
        self.all_or_none("keep a subagent's act", || {
            self.upsert_subagent_act_unguarded(patch, now)
        })
    }

    pub(super) fn upsert_subagent_act_unguarded(
        &self,
        patch: &SubagentActPatch<'_>,
        now: i64,
    ) -> Result<ActRecord, String> {
        self.save_text(Some(patch.thread_id))?;
        let existing: Option<ExistingSubagentAct> = self
            .conn
            .query_row(
                "SELECT id, kind, title, state, detail, at, seq FROM subagent_acts \
                 WHERE subagent_id = ?1 AND harness_call_id = ?2",
                params![patch.subagent_id, patch.harness_call_id],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        ActState::from(r.get::<_, String>(3)?),
                        r.get(4)?,
                        r.get::<_, Option<i64>>(5)?.map(|at| at as u64),
                        r.get::<_, Option<i64>>(6)?.map(|seq| seq as u64),
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not query subagent act: {e}"))?;

        let personal = super::withhold_act_detail(
            patch.kind,
            patch.title,
            existing.as_ref().map(|act| (act.1.as_str(), act.2.as_str())),
            patch.replace_detail,
        );
        let safe_detail = super::sanitize_act_detail_for_storage(patch.detail.filter(|_| !personal));
        let safe_title = patch.title.map(|t| super::strip_base64_png_payloads(t).into_owned());
        let redact_existing = personal || patch.detail.is_some_and(super::contains_base64_png_payload);
        let record = if let Some((id, cur_kind, mut new_title, cur_state, cur_detail, at, seq)) = existing {
            let mut new_kind = cur_kind;
            crate::mcp::update_act_identity(&mut new_kind, &mut new_title, patch.kind, safe_title);
            let new_state = patch.state.cloned().unwrap_or(cur_state);
            let new_detail = if patch.replace_detail || redact_existing {
                safe_detail
            } else {
                safe_detail.or(cur_detail)
            };
            self.conn
                .execute(
                    "UPDATE subagent_acts SET kind = ?1, title = ?2, state = ?3, detail = ?4 WHERE id = ?5",
                    params![new_kind, new_title, new_state.as_str(), new_detail, id],
                )
                .map_err(|e| format!("could not update subagent act: {e}"))?;
            let viewed_images = self.viewed_images_with_thumbnails(patch.thread_id, ActOwner::Subagent, &id)?;
            ActRecord {
                generated_image: None,
                viewed_images,
                id,
                kind: new_kind,
                title: new_title,
                state: new_state,
                detail: new_detail,
                at,
                seq,
            }
        } else {
            let seq = self.next_subagent_place(patch.subagent_id)?;
            let id = format!("act-{}", sys::random_hex(6));
            let new_kind = patch.kind.unwrap_or("other").to_string();
            let new_title = safe_title.unwrap_or_else(|| "Act".to_string());
            let new_state = patch.state.cloned().unwrap_or(ActState::Pending);
            let new_detail = safe_detail;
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
                        new_state.as_str(),
                        new_detail,
                        seq,
                        at
                    ],
                )
                .map_err(|e| format!("could not insert subagent act: {e}"))?;
            ActRecord {
                generated_image: None,
                viewed_images: Vec::new(),
                id,
                kind: new_kind,
                title: new_title,
                state: new_state,
                detail: new_detail,
                at: Some(at as u64),
                seq: Some(seq as u64),
            }
        };

        self.touch_thread(patch.thread_id, now)?;
        Ok(record)
    }
}
