use super::{Activity, GoalRevision, GoalStatus, RequestLink, VISIBLE};
use crate::store::Store;
use crate::store::threads::projects::{AGENT_HISTORY, has_message};
use crowbar_protocol::lever::{
    GoalEvidence, GoalEvidenceKind as Kind, GoalEvidenceState as State, NoteSource, note_hides_text,
};
use rusqlite::{OptionalExtension, params};
use serde_json::Value;

const RECENT: usize = 4;

impl Store {
    pub(crate) fn remember_goal_notes(&self, thread: &str, turn: u64, notes: &[(String, u64)]) -> rusqlite::Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        let Some((work, project)) = self
            .conn
            .prepare_cached(
                "SELECT w.id,g.project FROM goal_turns w JOIN project_goals g ON g.id=w.goal
             JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
             JOIN threads h ON h.id=w.thread AND h.project_id=g.project
             WHERE w.thread=?1 AND w.turn=?2 AND t.state='working'
               AND (g.thread=w.thread AND w.assignment IS NULL AND t.sent_by IS NULL OR EXISTS (
                  SELECT 1 FROM tasks a WHERE a.id=w.assignment AND a.child_thread=w.thread AND a.limited_to='parent'
                    AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=w.thread)))
               AND NOT h.archived AND h.project_choices IS NULL
               AND h.project_state IN ('matched','chosen')
               AND NOT EXISTS(SELECT 1 FROM thread_sides WHERE child=w.thread AND NOT independent)
               AND NOT EXISTS(SELECT 1 FROM goal_revisions r WHERE r.goal=w.goal AND r.revision>w.revision
                              AND (r.state IN ('stopped','finished') OR r.action='correct'))",
            )?
            .query_row(params![thread, turn as i64], |row| {
                Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
            })
            .optional()?
        else {
            return Ok(());
        };
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT OR REPLACE INTO goal_note_sources(work,note,revision)
                 SELECT ?1,id,revision FROM project_notes WHERE project=?2 AND id=?3 AND revision=?4",
            )?;
            for (id, revision) in notes.iter().take(RECENT + 1).rev() {
                insert.execute(params![work, project, id, *revision as i64])?;
            }
        }
        tx.execute(
            "DELETE FROM goal_note_sources WHERE work=?1 AND sequence IN (
                SELECT sequence FROM goal_note_sources WHERE work=?1 ORDER BY sequence DESC LIMIT -1 OFFSET ?2)",
            params![work, (RECENT + 1) as i64],
        )?;
        tx.execute(
            "UPDATE tasks SET used_goal_notes=1 WHERE id=(SELECT assignment FROM goal_turns WHERE id=?1)",
            [work],
        )?;
        tx.commit()
    }

    pub(crate) fn goal_file_observation(&self, thread: &str, turn: u64) -> Option<(String, Value)> {
        self.conn
            .prepare_cached(
                "SELECT w.wake_root,w.wake_event FROM goal_turns w JOIN threads h ON h.id=w.thread
             WHERE w.thread=?1 AND w.turn=?2 AND h.cwd=w.cwd AND h.copy_id IS w.copy_id",
            )
            .ok()?
            .query_row(params![thread, turn as i64], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })
            .ok()
            .and_then(|(root, event)| Some((root, serde_json::from_str(&event).ok()?)))
    }
}

impl Activity<'_> {
    pub(super) fn instructions(&self, goal: &GoalRevision, status: &mut GoalStatus) -> rusqlite::Result<()> {
        status.instruction_turn = self.db.prepare_cached(&format!(
            "{VISIBLE} SELECT max(v.turn) FROM visible v JOIN project_goals g ON g.id=v.goal AND g.thread=v.thread
             JOIN turns t ON t.thread_id=v.thread AND t.turn_number=v.turn
             WHERE t.from_person AND t.sent_by IS NULL AND NOT t.import_pending AND t.state<>'working' AND v.turn>g.turn"
        ))?.query_row(params![goal.goal,self.project,self.unavailable], |row| {
            Ok(row.get::<_,Option<i64>>(0)?.map(|turn| turn as u64))
        })?;
        status.decisions = self
            .db
            .prepare_cached(&format!(
                "{VISIBLE} SELECT v.thread,v.turn,r.id FROM visible v
             JOIN requests r ON r.thread_id=v.thread AND r.turn_number=v.turn
             WHERE r.state='answered' AND (r.subagent_id IS NULL OR EXISTS(
                SELECT 1 FROM subagents s WHERE s.id=r.subagent_id AND s.thread_id=v.thread AND s.owner_turn=v.turn))
             ORDER BY r.rowid DESC LIMIT ?4"
            ))?
            .query_map(
                params![goal.goal, self.project, self.unavailable, RECENT as i64],
                |row| {
                    Ok(RequestLink {
                        thread: row.get(0)?,
                        turn: row.get::<_, i64>(1)? as u64,
                        request: row.get(2)?,
                        share: false,
                    })
                },
            )?
            .collect::<rusqlite::Result<_>>()?;
        Ok(())
    }

    fn readable_source(&self, caller: &str, source: Option<&str>) -> rusqlite::Result<bool> {
        let Some(source) = source else { return Ok(true) };
        match NoteSource::parse(source) {
            Some(NoteSource::Passage(thread, point)) => Ok(!self.unavailable_history.contains(&thread)
                && self
                    .db
                    .prepare_cached(&format!("{AGENT_HISTORY} AND t.id=?2"))?
                    .exists([caller, thread])?
                && has_message(self.db, self.project, thread, point)?),
            Some(NoteSource::File(_) | NoteSource::Web(_)) => Ok(true),
            None => Ok(false),
        }
    }

    pub(super) fn file_evidence(&self, goal: &str, status: &mut GoalStatus) -> rusqlite::Result<()> {
        let mut files = self.db.prepare_cached(&format!(
            "{VISIBLE} SELECT v.thread,v.turn,v.revision,w.wake_event->>'$.file.path' FROM visible v
             JOIN goal_turns w ON w.id=v.id
             WHERE w.wake_wait IS NOT NULL AND CASE WHEN json_valid(w.wake_event) THEN
                w.wake_event->>'$.event'='file_changed' AND json_type(w.wake_event,'$.file.path')='text' END
             ORDER BY v.id DESC LIMIT ?4"
        ))?;
        let args = params![goal, self.project, self.unavailable, (RECENT + 1) as i64];
        let mut rows = files.query(args)?;
        while let Some(row) = rows.next()? {
            if status.evidence.len() == RECENT {
                status.earlier_evidence = true;
                break;
            }
            let path: String = row.get(3)?;
            status.evidence.push(GoalEvidence {
                kind: Kind::File,
                state: State::Unavailable,
                thread: row.get(0)?,
                turn: row.get::<_, i64>(1)? as u64,
                revision: row.get::<_, i64>(2)? as u64,
                path: (!note_hides_text(&path) && !path.contains(char::is_control)).then_some(path),
                note: None,
                note_revision: None,
            });
        }
        Ok(())
    }

    pub(super) fn note_evidence(&self, goal: &str, status: &mut GoalStatus) -> rusqlite::Result<()> {
        let mut sources = self.db.prepare_cached(&format!(
            "{VISIBLE} SELECT v.thread,v.turn,v.revision,n.id,s.revision,n.revision,n.source FROM visible v
             JOIN goal_note_sources s ON s.work=v.id LEFT JOIN project_notes n ON n.id=s.note AND n.project=?2
             ORDER BY s.sequence DESC LIMIT ?4"
        ))?;
        let mut notes = sources.query(params![goal, self.project, self.unavailable, (RECENT + 1) as i64])?;
        let mut count = 0;
        while let Some(row) = notes.next()? {
            if count == RECENT {
                status.earlier_evidence = true;
                break;
            }
            count += 1;
            let thread: String = row.get(0)?;
            let id: Option<String> = row.get(3)?;
            let saved: i64 = row.get(4)?;
            let current: Option<i64> = row.get(5)?;
            let source: Option<String> = row.get(6)?;
            let visible = id.is_some() && self.readable_source(&thread, source.as_deref())?;
            status.evidence.push(GoalEvidence {
                kind: Kind::Note,
                state: if !visible {
                    State::Unavailable
                } else if Some(saved) == current {
                    State::Unchanged
                } else {
                    State::Stale
                },
                thread,
                turn: row.get::<_, i64>(1)? as u64,
                revision: row.get::<_, i64>(2)? as u64,
                path: None,
                note: id.filter(|_| visible),
                note_revision: visible.then_some(saved as u64),
            });
        }
        Ok(())
    }
}
