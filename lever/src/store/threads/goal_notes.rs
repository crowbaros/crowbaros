use super::Store;
use super::projects::{AGENT_HISTORY, has_message};
use crate::store::ThreadRecord;
use crowbar_protocol::lever::{NoteSource, TurnOrigin};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

const TRACKED: usize = 5;
pub(super) const WITHHELD: &str = "This answer is withheld because Lever cannot verify all the project notes it used. Check the sources before relying on this result.";

fn can_read_notes(db: &Connection, project: &str, caller: &str, unavailable: &[&str]) -> rusqlite::Result<bool> {
    Ok(!unavailable.contains(&caller)
        && Store::agent_notes_project_on(db, caller)?.flatten().as_deref() == Some(project)
        && !db
            .prepare_cached("SELECT 1 FROM thread_sides WHERE child=?1 AND NOT independent")?
            .exists([caller])?)
}

pub(super) fn readable_source(
    db: &Connection,
    project: &str,
    caller: &str,
    source: Option<&str>,
    unavailable: &[&str],
) -> rusqlite::Result<bool> {
    if !can_read_notes(db, project, caller, unavailable)? {
        return Ok(false);
    }
    let Some(source) = source else { return Ok(true) };
    match NoteSource::parse(source) {
        Some(NoteSource::Passage(thread, point)) => Ok(!unavailable.contains(&thread)
            && db
                .prepare_cached(&format!("{AGENT_HISTORY} AND t.id=?2 AND t.project=?3"))?
                .exists([caller, thread, project])?
            && has_message(db, project, thread, point)?),
        Some(NoteSource::File(_) | NoteSource::Web(_)) => Ok(true),
        None => Ok(false),
    }
}

fn failed(error: rusqlite::Error) -> String {
    format!("Could not check the project notes for this turn. {error}")
}

impl Store {
    pub(crate) fn remember_goal_notes(&self, thread: &str, turn: u64, notes: &[(String, u64)]) -> rusqlite::Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        let Some(id) = self.conn.prepare_cached(
            "SELECT id FROM turns WHERE thread_id=?1 AND turn_number=?2 AND state='working' AND goal_project IS NOT NULL",
        )?.query_row(params![thread, turn as i64], |row| row.get::<_,i64>(0)).optional()? else {
            return Ok(());
        };
        let tx = self.conn.unchecked_transaction()?;
        {
            let mut insert = tx.prepare_cached(
                "INSERT OR REPLACE INTO goal_note_sources(turn_id,note,revision)
                 VALUES (?1,(SELECT id FROM project_notes WHERE id=?2 AND revision=?3),?3)",
            )?;
            for (note, revision) in notes.iter().take(TRACKED + 1).rev() {
                insert.execute(params![id, note, *revision as i64])?;
            }
        }
        tx.execute(
            "DELETE FROM goal_note_sources WHERE turn_id=?1 AND sequence IN (
                SELECT sequence FROM goal_note_sources WHERE turn_id=?1 ORDER BY sequence DESC LIMIT -1 OFFSET ?2)",
            params![id, (TRACKED + 1) as i64],
        )?;
        Self::mark_note_reader(&tx, thread, turn)?;
        tx.commit()
    }

    fn mark_note_reader(db: &Connection, thread: &str, turn: u64) -> rusqlite::Result<()> {
        db.execute(
            "UPDATE tasks SET used_goal_notes=1 WHERE child_thread=?1 AND child_turn=?2",
            params![thread, turn as i64],
        )?;
        Ok(())
    }

    pub(in crate::store) fn goal_notes_visible(
        db: &Connection,
        source: i64,
        recipient: &str,
        unavailable: &[&str],
    ) -> rusqlite::Result<Option<bool>> {
        let mut statement = db.prepare_cached(
            "WITH RECURSIVE inputs(id) AS (
                VALUES (?1) UNION SELECT i.source FROM goal_note_inputs i JOIN inputs a ON i.turn_id=a.id
             )
             SELECT t.thread_id,p.id,n.source,count(*) OVER (PARTITION BY a.id)
             FROM inputs a LEFT JOIN turns t ON t.id=a.id
             LEFT JOIN goal_note_sources s ON s.turn_id=a.id
             LEFT JOIN project_notes n ON n.id=s.note AND n.revision=s.revision AND n.project=t.goal_project
             LEFT JOIN projects p ON p.id=n.project AND p.visibility='visible' AND p.archive_id IS NULL
             WHERE a.id IS NULL OR s.sequence IS NOT NULL",
        )?;
        let mut rows = statement.query([source])?;
        let mut visible = None;
        while let Some(row) = rows.next()? {
            let Some(project) = row.get::<_, Option<String>>(1)? else {
                return Ok(Some(false));
            };
            let reader: String = row.get(0)?;
            if row.get::<_, i64>(3)? > TRACKED as i64 {
                return Ok(Some(false));
            }
            let source = row.get::<_, Option<String>>(2)?;
            if !readable_source(db, &project, recipient, source.as_deref(), unavailable)?
                || reader != recipient && !can_read_notes(db, &project, &reader, unavailable)?
            {
                return Ok(Some(false));
            }
            visible = Some(true);
        }
        Ok(visible)
    }

    pub(super) fn withhold_task_answer(
        &self,
        row: &rusqlite::Row<'_>,
        recipient: Option<&str>,
        unavailable: &[&str],
    ) -> rusqlite::Result<bool> {
        if !row.get::<_, bool>("used_goal_notes")? {
            return Ok(false);
        }
        let (Some(id), Some(recipient)) = (row.get::<_, Option<i64>>("answer_turn")?, recipient) else {
            return Ok(true);
        };
        Ok(Self::goal_notes_visible(&self.conn, id, recipient, unavailable)? != Some(true))
    }

    pub(in crate::store) fn plan_visible(
        db: &Connection,
        thread: &str,
        turn: u64,
        unavailable: &[&str],
    ) -> rusqlite::Result<bool> {
        let source = db
            .prepare_cached("SELECT id FROM turns WHERE thread_id=?1 AND turn_number=?2")?
            .query_row(params![thread, turn as i64], |r| r.get(0))
            .optional()?;
        let Some(source) = source else { return Ok(false) };
        Ok(Self::goal_notes_visible(db, source, thread, unavailable)? != Some(false))
    }

    pub(crate) fn wait_plan_visible(&self, thread: &str, wait: &str, unavailable: &[&str]) -> Result<bool, String> {
        let source = self
            .conn
            .prepare_cached("SELECT note_turn FROM waits WHERE id=?1 AND thread_id=?2")
            .and_then(|mut q| {
                q.query_row([wait, thread], |row| row.get::<_, Option<i64>>(0))
                    .optional()
            })
            .map_err(failed)?
            .flatten();
        let Some(source) = source else { return Ok(true) };
        Ok(Self::goal_notes_visible(&self.conn, source, thread, unavailable).map_err(failed)? != Some(false))
    }

    pub(crate) fn goal_inputs_visible(&self, thread: &str, turn: u64, unavailable: &[&str]) -> Result<bool, String> {
        let source = self
            .conn
            .prepare_cached(
                "SELECT id FROM turns WHERE thread_id=?1 AND turn_number=?2
               AND EXISTS(SELECT 1 FROM goal_note_inputs WHERE turn_id=turns.id)",
            )
            .and_then(|mut q| q.query_row(params![thread, turn as i64], |row| row.get(0)).optional())
            .map_err(failed)?;
        let Some(source) = source else { return Ok(true) };
        Ok(Self::goal_notes_visible(&self.conn, source, thread, unavailable).map_err(failed)? == Some(true))
    }

    pub(in crate::store) fn inherit_goal_notes(&self, source: i64, thread: &str, turn: u64) -> Result<(), String> {
        let copied = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO goal_note_inputs(turn_id,source)
             SELECT id,?3 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND id<>?3
               AND EXISTS(SELECT 1 FROM goal_note_readers WHERE id=?3)",
                params![thread, turn as i64, source],
            )
            .map_err(failed)?;
        if copied != 0 {
            Self::mark_note_reader(&self.conn, thread, turn).map_err(failed)?;
        }
        Ok(())
    }

    pub(crate) fn inherit_task_notes(
        &self,
        task: &str,
        thread: &str,
        turn: u64,
        unavailable: &[&str],
    ) -> Result<(), String> {
        let source = self
            .conn
            .prepare_cached(
                "SELECT c.id FROM tasks t JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE t.id=?1 AND t.used_goal_notes",
            )
            .and_then(|mut query| query.query_row([task], |r| r.get(0)).optional())
            .map_err(failed)?;
        if let Some(source) = source
            && Self::goal_notes_visible(&self.conn, source, thread, unavailable).map_err(failed)? == Some(true)
        {
            self.inherit_goal_notes(source, thread, turn)?;
        }
        Ok(())
    }

    pub(crate) fn inherit_prerequisite_notes(
        &self,
        thread: &str,
        turn: u64,
        unavailable: &[&str],
    ) -> Result<(), String> {
        let mut before = self
            .conn
            .prepare_cached(
                "SELECT p.id FROM tasks t JOIN task_prerequisites k ON k.task=t.id
             JOIN tasks p ON p.id=k.prerequisite
             WHERE t.child_thread=?1 AND t.child_turn=?2 AND p.used_goal_notes",
            )
            .map_err(failed)?;
        for task in before
            .query_map(params![thread, turn as i64], |r| r.get::<_, String>(0))
            .map_err(failed)?
        {
            self.inherit_task_notes(&task.map_err(failed)?, thread, turn, unavailable)?;
        }
        Ok(())
    }

    pub(in crate::store::threads) fn clear_note_plans(db: &Connection, note: &str) -> rusqlite::Result<()> {
        const AFFECTED: &str = "WITH RECURSIVE affected(id) AS (
            SELECT turn_id FROM goal_note_sources WHERE note=?1
            UNION SELECT i.turn_id FROM goal_note_inputs i JOIN affected a ON i.source=a.id
        )";
        db.execute(
            &format!(
                "{AFFECTED} UPDATE waits SET spec=json_remove(spec,'$.note')
            WHERE note_turn IN (SELECT id FROM affected) AND json_valid(spec)"
            ),
            [note],
        )?;
        db.execute(
            &format!(
                "{AFFECTED} UPDATE goal_turns SET wake_note=NULL
            WHERE wake_note IS NOT NULL AND (thread,turn) IN (
                SELECT t.thread_id,t.turn_number FROM turns t JOIN affected a ON t.id=a.id)"
            ),
            [note],
        )?;
        Ok(())
    }

    pub(crate) fn history_for_handoff(&self, thread: &str) -> Result<Option<ThreadRecord>, String> {
        let Some(mut record) = self.get_thread(thread)? else {
            return Ok(None);
        };
        let protected = self
            .conn
            .prepare_cached("SELECT turn_number FROM goal_note_readers WHERE thread_id=?1")
            .map_err(failed)?
            .query_map([thread], |r| r.get::<_, i64>(0).map(|turn| turn as u64))
            .map_err(failed)?
            .collect::<rusqlite::Result<BTreeSet<_>>>()
            .map_err(failed)?;
        for turn in &mut record.turns {
            if protected.contains(&turn.turn) {
                if matches!(turn.origin, Some(TurnOrigin::Wait | TurnOrigin::TaskResult)) {
                    turn.message.clear();
                }
                turn.answer.clear();
                turn.acts.clear();
                turn.subagents.clear();
                turn.error = None;
            }
        }
        Ok(Some(record))
    }
}
