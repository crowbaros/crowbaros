use super::Store;
use crowbar_protocol::lever::{TaskDeadline, TurnTiming};
use rusqlite::{OptionalExtension, params};
use std::collections::HashMap;

const TIME: &str = "r.turn_number,r.created_at,r.ended_at,
    (SELECT m.value FROM tasks a JOIN meta m ON m.key='task_deadline:'||a.id
        WHERE a.child_thread=r.thread_id AND a.child_turn=r.turn_number)";

pub(super) fn deadline(due: Option<String>, until: i64) -> Option<TaskDeadline> {
    due.and_then(|due_utc| {
        let seconds_until_due = due_utc
            .parse::<jiff::Timestamp>()
            .ok()?
            .as_second()
            .checked_sub(until)?;
        Some(TaskDeadline {
            due_utc,
            seconds_until_due,
        })
    })
}

fn measured(turn: u64, start: i64, ended: Option<i64>, due: Option<String>, now: i64) -> TurnTiming {
    let until = ended.unwrap_or(now);
    let elapsed_seconds = until.checked_sub(start).and_then(|s| u64::try_from(s).ok());
    TurnTiming {
        turn,
        elapsed_seconds,
        ended: ended.is_some(),
        deadline: deadline(due, until),
    }
}

fn timing(row: &rusqlite::Row<'_>, now: i64) -> rusqlite::Result<TurnTiming> {
    let turn: i64 = row.get(0)?;
    let turn = u64::try_from(turn).map_err(|_| rusqlite::Error::IntegralValueOutOfRange(0, turn))?;
    Ok(measured(turn, row.get(1)?, row.get(2)?, row.get(3)?, now))
}

fn failed(error: rusqlite::Error) -> String {
    format!("Could not check elapsed time. {error}")
}

impl Store {
    pub(crate) fn turn_timing(&self, thread: &str, turn: u64, now: i64) -> Result<Option<TurnTiming>, String> {
        let turn = i64::try_from(turn).map_err(|_| "Invalid turn number.")?;
        self.conn
            .prepare_cached(&format!(
                "SELECT {TIME} FROM turns r WHERE r.thread_id=?1 AND r.turn_number=?2"
            ))
            .and_then(|mut q| q.query_row(params![thread, turn], |row| timing(row, now)).optional())
            .map_err(failed)
    }

    pub(crate) fn activity_timings(&self, now: i64) -> Result<HashMap<String, TurnTiming>, String> {
        let mut q = self
            .conn
            .prepare_cached(&format!(
                "SELECT {TIME}, t.id FROM threads t JOIN turns r ON r.id=(
                SELECT id FROM turns WHERE thread_id=t.id ORDER BY turn_number DESC LIMIT 1)
             WHERE t.archived=0"
            ))
            .map_err(failed)?;
        q.query_map([], |row| Ok((row.get(4)?, timing(row, now)?)))
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn machine_activity_elapsed_time_follows_only_the_turn_and_the_actual_deadline(
            started in 0..4_000_000_000i64,
            elapsed in 0..1_000_000i64,
            offset in -1_000_000..1_000_000i64,
            ended in any::<bool>(),
        ) {
            let until = started+elapsed;
            let end = ended.then_some(until);
            let now = if ended {until+86_400} else {until};
            let due = jiff::Timestamp::from_second(until+offset).unwrap().to_string();
            let with = measured(1,started,end,Some(due),now);
            let without = measured(1,started,end,None,now);
            prop_assert_eq!(with.elapsed_seconds,Some(elapsed as u64));
            prop_assert_eq!(without.elapsed_seconds,with.elapsed_seconds);
            prop_assert_eq!(with.ended,ended);
            prop_assert_eq!(with.deadline.unwrap().seconds_until_due,offset);
            prop_assert!(without.deadline.is_none());
            prop_assert!(serde_json::to_value(&without).unwrap().get("deadline").is_none());
        }
    }

    #[test]
    fn machine_activity_a_changed_clock_is_not_a_zero_duration_or_a_deadline() {
        let clock = measured(1, 1500, None, None, 1499);
        assert_eq!(clock.elapsed_seconds, None);
        assert_eq!(clock.description(), "Turn 1 · Elapsed time unknown · No deadline");
    }
}
