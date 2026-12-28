use super::{Store, failed};
use crate::store::{WaitPlanCheck, WaitRecord};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct WaitPlanChanges {
    pub(crate) held: Vec<WaitRecord>,
    pub(crate) turns: BTreeSet<(String, u64)>,
}

impl Store {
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
        let plan = self
            .conn
            .prepare_cached(
                "SELECT note_turn,CASE WHEN held IS NOT 'goal-note' AND json_valid(spec) THEN json_type(spec,'$.note') IS 'text' ELSE 0 END
                 FROM waits WHERE id=?1 AND thread_id=?2 AND note_turn IS NOT NULL",
            )
            .and_then(|mut q| {
                q.query_row([wait, thread], |row| Ok((row.get(0)?, row.get::<_, bool>(1)?)))
                    .optional()
            })
            .map_err(failed)?;
        let Some((source, present)) = plan else { return Ok(true) };
        Ok(
            present
                && Self::goal_notes_visible(&self.conn, source, thread, unavailable).map_err(failed)? != Some(false),
        )
    }

    pub(in crate::store) fn remove_wait_plan(&self, id: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE waits SET spec=json_remove(spec,'$.note') WHERE id=?1 AND json_valid(spec)",
                [id],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(in crate::store::threads) fn clear_note_plans(db: &Connection, note: &str) -> rusqlite::Result<()> {
        db.execute(
            "WITH RECURSIVE affected(id) AS (
                SELECT turn_id FROM goal_note_sources WHERE note=?1
                UNION SELECT r.turn_id FROM goal_note_sources s JOIN task_message_notes m ON m.source=s.id
                    JOIN goal_note_receipts r ON r.group_id=m.group_id AND r.number=m.number WHERE s.note=?1
                UNION SELECT i.turn_id FROM goal_note_inputs i JOIN affected a ON i.source=a.id
             )
             INSERT OR IGNORE INTO changed_note_plans(id,thread,turn)
             SELECT w.id,t.thread_id,t.turn_number FROM affected a JOIN turns t ON t.id=a.id
             JOIN waits w ON w.note_turn=t.id
             WHERE CASE WHEN json_valid(w.spec) THEN json_type(w.spec,'$.note')='text' END
             UNION ALL
             SELECT w.wake_wait,w.thread,w.wake_turn FROM affected a JOIN turns t ON t.id=a.id
             JOIN goal_turns w ON w.thread=t.thread_id AND w.wake_turn=t.turn_number
             WHERE w.wake_note IS NOT NULL AND w.wake_wait IS NOT NULL",
            [note],
        )?;
        db.execute(
            "UPDATE waits SET spec=json_remove(spec,'$.note') WHERE id IN (SELECT id FROM changed_note_plans)
             AND json_valid(spec)",
            [],
        )?;
        db.execute(
            "UPDATE goal_turns SET wake_note=NULL WHERE wake_note IS NOT NULL
             AND (thread,wake_turn) IN (SELECT thread,turn FROM changed_note_plans)",
            [],
        )?;
        Ok(())
    }

    fn recheck_returned_plans(&self, unavailable: &[&str], changes: &mut WaitPlanChanges) -> rusqlite::Result<()> {
        let sources = self
            .conn
            .prepare_cached(
                "SELECT DISTINCT w.thread,w.wake_turn,t.id FROM goal_turns w JOIN goal_note_readers t
             ON t.thread_id=w.thread AND t.turn_number=w.wake_turn WHERE w.wake_note IS NOT NULL",
            )?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (thread, turn, id) in sources {
            if Self::goal_notes_visible(&self.conn, id, &thread, unavailable)? == Some(false) {
                self.conn.execute(
                    "UPDATE goal_turns SET wake_note=NULL WHERE thread=?1 AND wake_turn=?2 AND wake_note IS NOT NULL",
                    params![thread, turn],
                )?;
                changes.turns.insert((thread, turn as u64));
            }
        }
        Ok(())
    }

    pub(crate) fn recheck_wait_plans(
        &self,
        check: WaitPlanCheck<'_>,
        unavailable: &[&str],
        now: i64,
    ) -> Result<WaitPlanChanges, String> {
        self.all_or_none("check the saved wait plans", || {
            let mut changes = WaitPlanChanges::default();
            let lifting = match check {
                WaitPlanCheck::Notes => None,
                WaitPlanCheck::Sources => {
                    self.recheck_returned_plans(unavailable, &mut changes).map_err(failed)?;
                    None
                }
                WaitPlanCheck::Lift(thread) => Some(thread),
            };
            let plans = self
                .conn
                .prepare_cached(
                    "SELECT w.id,w.thread_id,t.turn_number FROM waits w JOIN turns t ON t.id=w.note_turn
                 WHERE w.note_turn IS NOT NULL AND (
                   (?1 IS NULL AND (w.held IS NULL OR w.id IN (SELECT id FROM changed_note_plans)
                       OR CASE WHEN json_valid(w.spec) THEN json_type(w.spec,'$.note')='text' END))
                   OR (w.thread_id=?1 AND w.held IS NOT NULL))
                 ORDER BY w.seq",
                )
                .and_then(|mut q| {
                    q.query_map([lifting], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, i64>(2)?))
                    })?
                    .collect::<rusqlite::Result<Vec<_>>>()
                })
                .map_err(failed)?;
            for (id, thread, turn) in plans {
                if self.wait_plan_visible(&thread, &id, unavailable)? {
                    continue;
                }
                if lifting.is_some() && !self.wait(&id)?.is_some_and(|record| record.lifts_on_message()) {
                    continue;
                }
                self.remove_wait_plan(&id)?;
                let Some(mut record) = self.wait(&id)? else { continue };
                if record.held.is_none() || lifting.is_some() {
                    let Some(held) = self.hold_wait(&id, "goal-note", now)? else {
                        continue;
                    };
                    record = held;
                }
                changes.turns.insert((thread, turn as u64));
                changes.held.push(record);
            }
            if lifting.is_none() {
                let mut removed = self
                    .conn
                    .prepare_cached("DELETE FROM changed_note_plans RETURNING thread,turn")
                    .map_err(failed)?;
                for row in removed
                    .query_map([], |r| Ok((r.get(0)?, r.get::<_, i64>(1)? as u64)))
                    .map_err(failed)?
                {
                    changes.turns.insert(row.map_err(failed)?);
                }
            }
            Ok(changes)
        })
    }
}
