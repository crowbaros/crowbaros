use super::{Store, failed};
use crate::store::{WaitLift, WaitPlanCheck, WaitRecord};
use rusqlite::{Connection, OptionalExtension};
use std::collections::BTreeSet;

#[derive(Default)]
pub(crate) struct WaitPlanChanges {
    pub(crate) held: Vec<WaitRecord>,
    pub(crate) turns: BTreeSet<(String, u64)>,
}

impl Store {
    pub(crate) fn wait_plan_visible(&self, thread: &str, wait: &str, unavailable: &[&str]) -> Result<bool, String> {
        let plan = self
            .conn
            .prepare_cached(
                "SELECT note_input,CASE WHEN held IS NOT 'goal-note' AND json_valid(spec) THEN json_type(spec,'$.note') IS 'text' ELSE 0 END
                 FROM waits WHERE id=?1 AND thread_id=?2 AND note_input IS NOT NULL",
            )
            .and_then(|mut q| {
                q.query_row([wait, thread], |row| Ok((row.get(0)?, row.get::<_, bool>(1)?)))
                    .optional()
            })
            .map_err(failed)?;
        let Some((source, present)) = plan else { return Ok(true) };
        Ok(present && Self::goal_notes_visible(&self.conn, source, thread, unavailable).map_err(failed)?)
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
            "WITH affected AS (
                SELECT i.turn_id,min(i.id) AS first_input FROM goal_note_sources s
                JOIN goal_note_inputs i ON i.source=s.id WHERE s.note=?1 GROUP BY i.turn_id
             ), plans AS (
                SELECT i.id,i.turn_id FROM affected a JOIN goal_note_inputs i
                  ON i.turn_id=a.turn_id AND i.id>=a.first_input
             )
             INSERT OR IGNORE INTO changed_note_plans(id,thread,turn)
             SELECT w.id,t.thread_id,t.turn_number FROM plans p JOIN turns t ON t.id=p.turn_id
             JOIN waits w ON w.note_input=p.id
             WHERE CASE WHEN json_valid(w.spec) THEN json_type(w.spec,'$.note')='text' END
             UNION ALL
             SELECT w.wake_wait,w.thread,w.wake_turn FROM plans p JOIN goal_turns w ON w.wake_input=p.id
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
             AND wake_wait IN (SELECT id FROM changed_note_plans)",
            [],
        )?;
        Ok(())
    }

    fn recheck_returned_plans(&self, unavailable: &[&str], changes: &mut WaitPlanChanges) -> rusqlite::Result<()> {
        let sources = self
            .conn
            .prepare_cached(
                "SELECT thread,wake_turn,wake_input FROM goal_turns
                 WHERE wake_input IS NOT NULL AND wake_note IS NOT NULL",
            )?
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?, row.get::<_, i64>(2)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for (thread, turn, id) in sources {
            if !Self::goal_notes_visible(&self.conn, id, &thread, unavailable)? {
                self.conn
                    .execute("UPDATE goal_turns SET wake_note=NULL WHERE wake_input=?1", [id])?;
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
            let (lifting, lift) = match check {
                WaitPlanCheck::Notes => (None, WaitLift::Message),
                WaitPlanCheck::Sources => {
                    self.recheck_returned_plans(unavailable, &mut changes).map_err(failed)?;
                    (None, WaitLift::Message)
                }
                WaitPlanCheck::Lift(thread, lift) => (Some(thread), lift),
            };
            let plans = self
                .conn
                .prepare_cached(
                    "SELECT w.id,w.thread_id,t.turn_number FROM waits w JOIN goal_note_inputs i ON i.id=w.note_input
                 JOIN turns t ON t.id=i.turn_id
                 WHERE w.note_input IS NOT NULL AND (
                   (?1 IS NULL AND (w.held IS NULL OR w.id IN (SELECT id FROM changed_note_plans)
                       OR CASE WHEN json_valid(w.spec) THEN json_type(w.spec,'$.note')='text' END))
                   OR (w.thread_id=?1 AND w.held IS NOT NULL AND (?2 OR w.seq IN (SELECT seq FROM deferred_waits))))
                 ORDER BY w.seq",
                )
                .and_then(|mut q| {
                    q.query_map(rusqlite::params![lifting, lift == WaitLift::Message], |r| {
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
