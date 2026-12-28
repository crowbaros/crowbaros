use super::{Activity, GoalRevision, GoalStatus, RequestLink, VISIBLE};
use crate::store::Store;
use crate::store::threads::goal_notes::readable_source;
use crowbar_protocol::lever::{GoalEvidence, GoalEvidenceKind as Kind, GoalEvidenceState as State, note_hides_text};
use rusqlite::params;
use serde_json::Value;

const RECENT: usize = 4;

impl Store {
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
             JOIN turns t ON t.thread_id=v.thread AND t.turn_number=v.turn
             JOIN goal_note_sources s ON s.turn_id=t.id LEFT JOIN project_notes n ON n.id=s.note AND n.project=?2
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
            let visible = id.is_some()
                && readable_source(
                    self.db,
                    self.project,
                    &thread,
                    source.as_deref(),
                    self.unavailable_history,
                )?;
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
