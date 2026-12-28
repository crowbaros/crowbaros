mod messages;
mod plans;

use super::Store;
use super::projects::{AGENT_HISTORY, has_message};
use crate::store::ThreadRecord;
use crowbar_protocol::lever::{NoteSource, TurnOrigin};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

pub(super) const WITHHELD: &str = "This answer is withheld because Lever cannot verify all the project notes it used. Check the sources before relying on this result.";

const NOTE_DETAILS: &str = "SELECT DISTINCT i.reader,p.id,n.source
    FROM goal_note_inputs bound JOIN goal_note_inputs i ON i.turn_id=bound.turn_id AND i.id<=bound.id
    LEFT JOIN goal_note_sources s ON s.id=i.source
    LEFT JOIN project_notes n ON n.id=s.note AND n.revision=s.revision AND n.project=s.project
    LEFT JOIN projects p ON p.id=n.project AND p.visibility='visible' AND p.archive_id IS NULL
    WHERE bound.id=?1";

enum NoteUse {
    Input,
    Relay,
}

fn can_read_notes(db: &Connection, project: &str, caller: &str, unavailable: &[&str]) -> rusqlite::Result<bool> {
    Ok(!unavailable.contains(&caller)
        && Store::agent_notes_project_on(db, caller)?.flatten().as_deref() == Some(project)
        && !db
            .prepare_cached("SELECT 1 FROM thread_sides WHERE child=?1 AND NOT independent")?
            .exists([caller])?)
}

fn current_note(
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
        Some(NoteSource::Passage(thread, point)) => {
            Ok(can_read_notes(db, project, thread, unavailable)? && has_message(db, project, thread, point)?)
        }
        Some(NoteSource::File(_) | NoteSource::Web(_)) => Ok(true),
        None => Ok(false),
    }
}

pub(super) fn readable_source(
    db: &Connection,
    project: &str,
    caller: &str,
    source: Option<&str>,
    unavailable: &[&str],
) -> rusqlite::Result<bool> {
    if !current_note(db, project, caller, source, unavailable)? {
        return Ok(false);
    }
    let Some(NoteSource::Passage(thread, _)) = source.and_then(NoteSource::parse) else {
        return Ok(true);
    };
    db.prepare_cached(&format!("{AGENT_HISTORY} AND t.id=?2 AND t.project=?3"))?
        .exists([caller, thread, project])
}

fn failed(error: rusqlite::Error) -> String {
    format!("Could not check the project notes for this turn. {error}")
}

impl Store {
    pub(crate) fn remember_goal_notes(&self, thread: &str, turn: u64, notes: &[(String, u64)]) -> rusqlite::Result<()> {
        if notes.is_empty() {
            return Ok(());
        }
        let Some((id, project)) = self
            .conn
            .prepare_cached(
                "WITH RECURSIVE owners(thread,turn) AS (
                    VALUES (?1,?2)
                    UNION
                    SELECT g.parent_thread,g.parent_turn FROM owners o
                    JOIN tasks a ON a.child_thread=o.thread AND a.child_turn=(
                        SELECT max(child_turn) FROM tasks WHERE child_thread=o.thread AND child_turn<=o.turn)
                    JOIN task_groups g ON g.id=a.group_id
                    WHERE a.child_turn=o.turn OR NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=o.thread)
                 )
                 SELECT t.id,coalesce(t.goal_project,(
                     SELECT c.project FROM owners o JOIN project_conversations c ON c.thread=o.thread
                     WHERE o.thread<>t.thread_id OR (t.sent_by IS NULL AND
                        (t.from_person OR t.origin IN ('wait','task-result','harness')))
                 )) AS note_project FROM turns t
                 WHERE t.thread_id=?1 AND t.turn_number=?2 AND t.state='working' AND note_project IS NOT NULL",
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
                "INSERT INTO goal_note_sources(turn_id,note,revision,project,sequence)
                 VALUES (?1,(SELECT id FROM project_notes WHERE id=?2 AND revision=?3 AND project=?4),?3,?4,
                         (SELECT coalesce(max(sequence),0)+1 FROM goal_note_sources))
                 ON CONFLICT(turn_id,note,revision) DO UPDATE SET sequence=excluded.sequence RETURNING id",
            )?;
            let mut remember =
                tx.prepare_cached("INSERT OR IGNORE INTO goal_note_inputs(turn_id,source,reader) VALUES(?1,?2,?3)")?;
            for (note, revision) in notes.iter().rev() {
                let source: i64 = insert.query_row(params![id, note, *revision as i64, project], |r| r.get(0))?;
                remember.execute(params![id, source, thread])?;
            }
        }
        Self::mark_note_reader(&tx, thread, turn)?;
        tx.commit()
    }

    fn mark_note_reader(db: &Connection, thread: &str, turn: u64) -> rusqlite::Result<()> {
        db.execute(
            "UPDATE turns SET child_session_notes=1 WHERE thread_id=?1 AND turn_number=?2
             AND EXISTS(SELECT 1 FROM tasks WHERE child_thread=?1)
             AND NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=?1)",
            params![thread, turn as i64],
        )?;
        db.execute(
            "UPDATE tasks SET used_goal_notes=1 WHERE child_thread=?1 AND child_turn=?2",
            params![thread, turn as i64],
        )?;
        Ok(())
    }

    pub(crate) fn note_reader(&self, thread: &str, turn: u64) -> Result<Option<i64>, String> {
        self.conn
            .prepare_cached("SELECT last_input FROM goal_note_readers WHERE thread_id=?1 AND turn_number=?2")
            .and_then(|mut query| query.query_row(params![thread, turn as i64], |r| r.get(0)).optional())
            .map_err(failed)
    }

    pub(in crate::store) fn goal_notes_visible(
        db: &Connection,
        source: i64,
        recipient: &str,
        unavailable: &[&str],
    ) -> rusqlite::Result<bool> {
        Self::check_sources(db, source, recipient, unavailable, NoteUse::Input)
    }

    fn check_sources(
        db: &Connection,
        input: i64,
        recipient: &str,
        unavailable: &[&str],
        usage: NoteUse,
    ) -> rusqlite::Result<bool> {
        let check = match usage {
            NoteUse::Input => current_note,
            NoteUse::Relay => readable_source,
        };
        let mut statement = db.prepare_cached(NOTE_DETAILS)?;
        let mut rows = statement.query([input])?;
        let mut visible = false;
        while let Some(row) = rows.next()? {
            let (Some(reader), Some(project)) = (row.get::<_, Option<String>>(0)?, row.get::<_, Option<String>>(1)?)
            else {
                return Ok(false);
            };
            let source = row.get::<_, Option<String>>(2)?;
            if !check(db, &project, recipient, source.as_deref(), unavailable)?
                || reader != recipient && !can_read_notes(db, &project, &reader, unavailable)?
            {
                return Ok(false);
            }
            visible = true;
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
        let (Some(id), Some(recipient)) = (row.get::<_, Option<i64>>("answer_input")?, recipient) else {
            return Ok(true);
        };
        Ok(!Self::check_sources(
            &self.conn,
            id,
            recipient,
            unavailable,
            NoteUse::Relay,
        )?)
    }

    pub(crate) fn goal_inputs_visible(&self, thread: &str, turn: u64, unavailable: &[&str]) -> Result<bool, String> {
        let Some(source) = self.note_reader(thread, turn)? else {
            return Ok(true);
        };
        Self::goal_notes_visible(&self.conn, source, thread, unavailable).map_err(failed)
    }

    pub(in crate::store) fn inherit_goal_notes(&self, source: i64, thread: &str, turn: u64) -> Result<(), String> {
        let target: i64 = self
            .conn
            .prepare_cached("SELECT id FROM turns WHERE thread_id=?1 AND turn_number=?2 AND state='working'")
            .and_then(|mut q| q.query_row(params![thread, turn as i64], |row| row.get(0)))
            .map_err(failed)?;
        let copied = self
            .conn
            .execute(
                "WITH inputs AS (
                   SELECT i.source,i.reader FROM goal_note_inputs bound
                   JOIN goal_note_inputs i ON i.turn_id=bound.turn_id AND i.id<=bound.id WHERE bound.id=?3
                 ), received AS (SELECT * FROM inputs UNION SELECT source,?1 FROM inputs)
                 INSERT OR IGNORE INTO goal_note_inputs(turn_id,source,reader)
                 SELECT ?2,source,reader FROM received",
                params![thread, target, source],
            )
            .map_err(failed)?;
        if copied != 0 {
            Self::mark_note_reader(&self.conn, thread, turn).map_err(failed)?;
        }
        Ok(())
    }

    pub(super) fn brief_notes_visible(&self, parent: &str, group: &str, unavailable: &[&str]) -> Result<bool, String> {
        let input = self
            .conn
            .prepare_cached("SELECT note_input FROM task_groups WHERE parent_thread=?1 AND id=?2")
            .and_then(|mut q| q.query_row([parent, group], |row| row.get::<_, Option<i64>>(0)))
            .map_err(failed)?;
        let Some(input) = input else { return Ok(true) };
        Self::goal_notes_visible(&self.conn, input, parent, unavailable).map_err(failed)
    }

    pub(super) fn inherit_brief_notes(&self, task: &str) -> Result<(), String> {
        let input = self
            .conn
            .prepare_cached(
                "SELECT g.note_input,t.child_thread,t.child_turn FROM tasks t JOIN task_groups g ON g.id=t.group_id
             WHERE t.id=?1 AND t.child_thread IS NOT NULL AND g.note_input IS NOT NULL",
            )
            .and_then(|mut query| {
                query
                    .query_row([task], |r| Ok((r.get(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?)))
                    .optional()
            })
            .map_err(failed)?;
        if let Some((source, thread, turn)) = input {
            self.inherit_goal_notes(source, &thread, turn as u64)?;
        }
        Ok(())
    }

    pub(super) fn continue_assignment_notes(&self, child: &str, turn: u64) -> Result<(), String> {
        let copied = self
            .conn
            .execute(
                "INSERT OR IGNORE INTO goal_note_inputs(turn_id,source,reader)
                 SELECT t.id,i.source,i.reader FROM turns t JOIN turns earlier ON earlier.thread_id=t.thread_id
                 JOIN goal_note_inputs i ON i.turn_id=earlier.id
                 WHERE t.thread_id=?1 AND t.turn_number=?2 AND earlier.turn_number<?2 AND earlier.child_session_notes",
                params![child, turn as i64],
            )
            .map_err(failed)?;
        if copied != 0 {
            Self::mark_note_reader(&self.conn, child, turn).map_err(failed)?;
            self.conn
                .execute(
                    "UPDATE turns SET child_session_notes=0 WHERE thread_id=?1 AND turn_number<?2 AND child_session_notes",
                    params![child, turn as i64],
                )
                .map_err(failed)?;
        }
        Ok(())
    }

    pub(super) fn task_note_source(&self, task: &str) -> Result<Option<i64>, String> {
        self.conn
            .prepare_cached(
                "SELECT c.last_input FROM tasks t JOIN goal_note_readers c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE t.id=?1 AND t.used_goal_notes",
            )
            .and_then(|mut query| query.query_row([task], |r| r.get(0)).optional())
            .map_err(failed)
    }

    pub(crate) fn inherit_task_notes(
        &self,
        task: &str,
        thread: &str,
        turn: u64,
        unavailable: &[&str],
    ) -> Result<(), String> {
        if let Some(source) = self.task_note_source(task)?
            && Self::check_sources(&self.conn, source, thread, unavailable, NoteUse::Relay).map_err(failed)?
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
                if matches!(
                    turn.origin,
                    Some(TurnOrigin::Assignment | TurnOrigin::Wait | TurnOrigin::TaskResult)
                ) {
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
