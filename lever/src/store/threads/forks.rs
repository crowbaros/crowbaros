use super::Store;
use crate::harness::{ForkTurn, NativeFork};
use crate::project::ProjectError;
use crate::sys;
use crowbar_protocol::lever::{ForkMessage, ForkOrigin, ForkPoint, ForkThread};
use rusqlite::{Connection, OptionalExtension, Row, params};

pub(super) const LAST_REPLY: &str = "(SELECT turn_number FROM turns
    WHERE thread_id=t.id AND state='done' AND ended_at IS NOT NULL AND import_pending=0 AND answer<>''
    AND trim(answer,char(9,10,13,32))<>'' ORDER BY coalesce(resume_after,turn_number) DESC,turn_number LIMIT 1)";

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

pub(super) fn origin(row: &Row<'_>) -> rusqlite::Result<Option<ForkOrigin>> {
    let Some(thread) = row.get("source")? else {
        return Ok(None);
    };
    let column = row.as_ref().column_index("message")?;
    let message = serde_json::from_str(&row.get::<_, String>(column)?).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(column, rusqlite::types::Type::Text, Box::new(error))
    })?;
    Ok(Some(ForkOrigin {
        thread,
        point: ForkPoint {
            turn: row.get::<_, i64>("boundary")? as u64,
            message,
        },
        before: row.get("before")?,
        native: row.get("native")?,
        copy: row.get("copy_id")?,
    }))
}

fn previous(conn: &Connection, request: &ForkThread) -> Result<Option<(String, ForkOrigin)>, ProjectError> {
    let saved = conn
        .query_row(
            "SELECT f.thread_id,f.source,f.boundary,f.message,f.before,f.native,f.latest,t.copy_id,t.archived
             FROM thread_forks f LEFT JOIN threads t ON t.id=f.thread_id WHERE request_key=?1",
            [&request.key],
            |r| {
                Ok((
                    r.get::<_, String>("thread_id")?,
                    origin(r)?,
                    r.get::<_, bool>("latest")?,
                    r.get::<_, Option<bool>>("archived")?,
                ))
            },
        )
        .optional()?;
    let Some((id, Some(origin), latest, archived)) = saved else {
        return Ok(None);
    };
    if request.thread != origin.thread
        || request.before != origin.before
        || request.point != (!latest).then_some(origin.point)
    {
        return Err(invalid("This key already belongs to another fork."));
    }
    if archived != Some(false) {
        return Err(invalid("The fork is no longer available."));
    }
    Ok(Some((id, origin)))
}

fn resolve(conn: &Connection, request: &ForkThread) -> Result<ForkPoint, ProjectError> {
    let latest = conn.query_row(
        &format!("SELECT {LAST_REPLY} FROM threads t WHERE t.id=?1 AND NOT t.needs_history
             AND t.project_choices IS NULL AND (t.project_state IN ('matched','chosen') OR (t.project_state='pending' AND t.project_id IS NULL))"),
        [&request.thread],
        |row| row.get::<_,Option<i64>>(0),
    ).optional()?.ok_or_else(|| invalid("Open an available, independent conversation with a known project choice."))?;
    if request.before {
        let Some(point) = request.point else {
            return Err(invalid("Choose a saved message."));
        };
        let turn = i64::try_from(point.turn)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("Choose a saved message."))?;
        let exists = match point.message {
            ForkMessage::Message => {
                if turn < 2 {
                    return Err(invalid("Choose a saved message after the first turn."));
                }
                conn.query_row(
                    "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND NOT import_pending
                       AND origin IS NULL AND (message<>'' OR images IS NOT NULL OR documents IS NOT NULL))
                     AND EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?3 AND NOT import_pending)",
                    params![request.thread, turn, turn - 1],
                    |r| r.get::<_, bool>(0),
                )?
            }
            ForkMessage::Steer(index) => conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND NOT import_pending)
                 AND EXISTS(SELECT 1 FROM steers WHERE thread_id=?1 AND turn_number=?2 ORDER BY id LIMIT 1 OFFSET ?3)",
                params![request.thread, turn, index],
                |r| r.get::<_, bool>(0),
            )?,
            ForkMessage::Reply => return Err(invalid("Choose a saved message after the first turn.")),
        };
        if !exists {
            return Err(invalid("Choose a saved message."));
        }
        return Ok(point);
    }
    if let Some(point) = request.point {
        let turn = i64::try_from(point.turn)
            .ok()
            .filter(|n| *n > 0)
            .ok_or_else(|| invalid("Choose a saved message."))?;
        let exists = conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND NOT import_pending
               AND CASE ?3
                  WHEN 'message' THEN origin IS NULL AND (message<>'' OR images IS NOT NULL OR documents IS NOT NULL)
                  WHEN 'reply' THEN state='done' AND ended_at IS NOT NULL AND trim(answer,char(9,10,13,32))<>''
                  ELSE 1 END)",
            params![
                request.thread,
                turn,
                match point.message {
                    ForkMessage::Message => "message",
                    ForkMessage::Reply => "reply",
                    ForkMessage::Steer(_) => "steer",
                }
            ],
            |r| r.get::<_, bool>(0),
        )?;
        if !exists {
            return Err(invalid("Choose a saved message or a completed reply."));
        }
        return Ok(point);
    }
    Ok(ForkPoint {
        turn: latest.ok_or_else(|| invalid("Fork needs a completed reply. Wait for the first answer."))? as u64,
        message: ForkMessage::Reply,
    })
}

fn inherit(conn: &Connection, thread: &str, origin: &ForkOrigin) -> Result<(), ProjectError> {
    let source = &origin.thread;
    let point = origin.point;
    let (turn, steer, steer_inclusive, prefix) = if origin.before {
        match point.message {
            ForkMessage::Message => ((point.turn - 1) as i64, None, true, None),
            ForkMessage::Steer(index) => {
                let turn = point.turn as i64;
                let (id, at, answer) = conn
                    .query_row(
                        "SELECT s.id,s.at,t.reply FROM steers s JOIN live_turns t USING (thread_id,turn_number)
                     WHERE s.thread_id=?1 AND s.turn_number=?2 ORDER BY s.id LIMIT 1 OFFSET ?3",
                        params![source, turn, index],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)? as usize,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()?
                    .ok_or_else(|| invalid("Choose a saved message in this turn."))?;
                let text = answer
                    .get(..at)
                    .ok_or_else(|| invalid("The saved message boundary is unavailable."))?;
                (turn, Some(id), false, Some(text.to_string()))
            }
            ForkMessage::Reply => return Err(invalid("Choose a saved message after the first turn.")),
        }
    } else {
        let turn = point.turn as i64;
        let (steer, prefix) = match point.message {
            ForkMessage::Message => (Some(0), Some(String::new())),
            ForkMessage::Reply => (None, None),
            ForkMessage::Steer(index) => {
                let (id, at, answer) = conn
                    .query_row(
                        "SELECT s.id,s.at,t.reply FROM steers s JOIN live_turns t USING (thread_id,turn_number)
                     WHERE s.thread_id=?1 AND s.turn_number=?2 ORDER BY s.id LIMIT 1 OFFSET ?3",
                        params![source, turn, index],
                        |r| {
                            Ok((
                                r.get::<_, i64>(0)?,
                                r.get::<_, i64>(1)? as usize,
                                r.get::<_, String>(2)?,
                            ))
                        },
                    )
                    .optional()?
                    .ok_or_else(|| invalid("Choose a saved message in this turn."))?;
                let text = answer
                    .get(..at)
                    .ok_or_else(|| invalid("The saved message boundary is unavailable."))?;
                (Some(id), Some(text.to_string()))
            }
        };
        (turn, steer, true, prefix)
    };
    conn.execute(
        "INSERT INTO turns (thread_id,turn_number,message,answer,state,mode,origin,created_at,ended_at,sender,sent_input)
         SELECT ?1,turn_number,
            CASE WHEN origin='task-result' THEN 'Task results omitted.'
                 WHEN message='' AND (images IS NOT NULL OR documents IS NOT NULL) THEN 'Attachment omitted.'
                 ELSE message END,
            CASE WHEN turn_number=?3 THEN coalesce(?4,reply) ELSE reply END,
            CASE WHEN turn_number=?3 AND ?4 IS NOT NULL THEN 'done'
                 WHEN state='working' THEN 'interrupted' ELSE state END,
            mode,origin,created_at,CASE WHEN turn_number=?3 AND ?4 IS NOT NULL THEN NULL ELSE ended_at END,sender,sent_input
         FROM live_turns WHERE thread_id=?2 AND turn_number<=?3 ORDER BY turn_number",
        params![thread, source, turn, prefix],
    )?;
    conn.execute(
        "WITH copied AS (
             SELECT t.id,i.source,i.reader FROM turns t JOIN turns s ON s.turn_number=t.turn_number
             JOIN goal_note_inputs i ON i.turn_id=s.id WHERE t.thread_id=?1 AND s.thread_id=?2
         )
         INSERT INTO goal_note_inputs(turn_id,source,reader)
         SELECT * FROM copied UNION SELECT id,source,?1 FROM copied",
        params![thread, source],
    )?;
    conn.execute(
        "INSERT INTO steers (thread_id,turn_number,text,at,seq,created_at,sender,sent_input)
         SELECT ?1,turn_number,CASE WHEN text='' THEN 'Attachment omitted.' ELSE text END,at,seq,created_at,sender,sent_input
         FROM steers WHERE thread_id=?2 AND turn_number<=?3
           AND (turn_number<?3 OR ?4 IS NULL OR (?5 AND id<=?4) OR (NOT ?5 AND id<?4)) ORDER BY id",
        params![thread, source, turn, steer, steer_inclusive],
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn is_fork(&self, thread: &str) -> rusqlite::Result<bool> {
        self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM thread_forks WHERE thread_id=?1)",
            [thread],
            |r| r.get(0),
        )
    }

    pub(crate) fn native_fork(
        &self,
        thread: &str,
        turn: u64,
        instance: &str,
        mut budget: usize,
    ) -> rusqlite::Result<Option<NativeFork>> {
        if !(2..=33).contains(&turn) {
            return Ok(None);
        }
        let boundary = (turn - 1) as i64;
        let Some((source, session, continuation_key)) = self
            .conn
            .query_row(
                "SELECT s.id,s.harness_session_id,s.session_continuation_key FROM thread_forks f
                JOIN threads s ON s.id=f.source JOIN threads t ON t.id=f.thread_id
             WHERE f.thread_id=?1
               AND ((f.before=0 AND f.boundary=?2) OR (f.before=1 AND f.boundary=?2 + 1 AND f.message='\"message\"'))
               AND t.copy_id IS NULL AND s.copy_id IS NULL AND f.native=0
               AND NOT EXISTS(SELECT 1 FROM shared_copy_folders w JOIN thread_sides b ON b.child=w.thread
                              WHERE w.thread=s.id AND w.cwd=s.cwd)
               AND s.harness_instance=?3 AND s.session_instance=?3 AND t.harness_instance=?3
               AND s.harness_session_id<>'' AND s.session_continuation_key<>''
               AND NOT s.needs_history AND NOT s.needs_handoff AND s.project_choices IS NULL
               AND s.cwd=t.cwd AND s.project_id IS t.project_id AND t.handoff_kind='fork'
               AND t.needs_handoff AND t.harness_session_id IS NULL",
                params![thread, boundary, instance],
                |r| Ok((r.get::<_, String>(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        if self.agent_history_access(&source, &source)?.is_none() {
            return Ok(None);
        }
        let mut statement = self.conn.prepare(
            "SELECT s.continuation_ref,s.message,s.answer FROM turns s JOIN turns t USING(turn_number)
             WHERE s.thread_id=?1 AND t.thread_id=?2 AND s.turn_number BETWEEN 1 AND ?3
               AND s.state='done' AND t.ended_at IS NOT NULL AND NOT s.import_pending
               AND s.continuation_ref<>'' AND s.message=t.message AND s.answer=t.answer
               AND s.shares IS NULL AND s.origin IS NULL AND s.sender IS NULL AND t.sender IS NULL
               AND s.images IS NULL AND s.documents IS NULL
               AND NOT EXISTS(SELECT 1 FROM goal_note_readers WHERE id=s.id)
               AND NOT EXISTS(SELECT 1 FROM steers WHERE thread_id=s.thread_id AND turn_number=s.turn_number)
               AND NOT EXISTS(SELECT 1 FROM acts WHERE thread_id=s.thread_id AND turn_number=s.turn_number)
             ORDER BY s.turn_number",
        )?;
        let rows = statement.query_map(params![source, thread, boundary], |r| {
            Ok(ForkTurn {
                reference: r.get(0)?,
                message: r.get(1)?,
                answer: r.get(2)?,
            })
        })?;
        let mut turns = Vec::new();
        for row in rows {
            let row = row?;
            let Some(left) = budget.checked_sub(row.message.len() + row.answer.len()) else {
                return Ok(None);
            };
            budget = left;
            turns.push(row);
        }
        Ok((turns.len() == boundary as usize).then_some(NativeFork {
            session,
            continuation_key,
            turns,
            known_sessions: None,
        }))
    }

    pub(crate) fn fork_thread(&self, request: &ForkThread, now: i64) -> Result<(String, ForkOrigin), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        if let Some(receipt) = previous(&tx, request)? {
            return Ok(receipt);
        }
        if self.agent_history_access(&request.thread, &request.thread)?.is_none()
            || self
                .side_link(&request.thread)
                .map_err(ProjectError::Storage)?
                .is_some_and(|side| !side.independent)
        {
            return Err(invalid("Choose an available, independent thread."));
        }
        let point = resolve(&tx, request)?;
        let shared = self
            .shared_copy(&request.thread)
            .map_err(ProjectError::Storage)?
            .is_some();
        let copy = if shared {
            self.copy_for_thread(&request.thread)?.map(|(copy, _)| copy)
        } else {
            self.thread_copy(&request.thread)?
        };
        let origin = ForkOrigin {
            thread: request.thread.clone(),
            point,
            before: request.before,
            native: false,
            copy: None,
        };
        let thread = format!("t-{}", sys::random_hex(6));
        tx.execute(
            "INSERT INTO threads(id,title,cwd,project_id,project_state,harness_instance,harness_name,
                 mode,model,effort,switches,created_at,updated_at,needs_handoff,handoff_kind,
                 baseline,baseline_instance,mode_named)
             SELECT ?1,'Fork · ' || substr(title,1,100),CASE WHEN project_id IS NULL THEN cwd ELSE coalesce(?4,cwd) END,
                 project_id,'chosen',harness_instance,harness_name,
                 mode,model,effort,switches,?2,?2,1,'fork',
                 baseline,baseline_instance,mode_named AND baseline_instance IS NOT harness_instance FROM threads WHERE id=?3",
            params![thread, now, request.thread, copy.as_ref().map(|c| &c.source.path)],
        )?;
        if shared {
            tx.execute(
                "INSERT INTO shared_copy_folders(thread,cwd,copy_id,folder_fingerprint)
                 SELECT t.id,w.cwd,w.copy_id,w.folder_fingerprint FROM shared_copy_folders w
                 JOIN threads t ON t.id=?1 AND t.cwd=w.cwd AND t.project_id IS NULL WHERE w.thread=?2",
                params![thread, request.thread],
            )?;
        }
        tx.execute(
            "INSERT INTO meta(key,value) SELECT 'access_source:'||?1,value FROM meta WHERE key='access_source:'||?2",
            params![thread, request.thread],
        )?;
        inherit(&tx, &thread, &origin)?;
        let message = serde_json::to_string(&point.message).map_err(|e| ProjectError::Storage(e.to_string()))?;
        tx.execute(
            "INSERT INTO thread_forks(thread_id,request_key,source,boundary,message,latest,before)
             VALUES(?1,?2,?3,?4,?5,?6,?7)",
            params![
                thread,
                request.key,
                request.thread,
                point.turn as i64,
                message,
                request.point.is_none(),
                request.before
            ],
        )?;
        tx.commit()?;
        Ok((thread, origin))
    }
}
