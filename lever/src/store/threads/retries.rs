use super::Store;
use crowbar_protocol::lever::{RetryState, StartFailure, TaskRetry};
use rusqlite::{OptionalExtension, params};

/// What Lever may do after a start of an assignment failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NextStart {
    /// The task waits for the start with this number.
    Waits(u32),
    /// Nothing was sent, and every start is used.
    Spent,
    /// The prompt may have left Lever, or the assignment may not go on.
    No,
}

impl NextStart {
    /// How many times Lever starts one assignment, the first start included.
    pub(crate) const LIMIT: u32 = 3;
}

pub(super) fn summary(row: &rusqlite::Row<'_>, active: bool) -> rusqlite::Result<Option<TaskRetry>> {
    let Some(reason) = row.get::<_, Option<String>>("start_failure")? else {
        return Ok(None);
    };
    let starts: u32 = row.get("starts")?;
    let waits = active && starts < NextStart::LIMIT && row.get::<_, bool>("last_start_failed")?;
    let state = if waits {
        RetryState::Waiting
    } else if row.get("never_sent")? {
        RetryState::Unsent
    } else {
        RetryState::Started
    };
    Ok(Some(TaskRetry {
        attempt: starts + u32::from(waits),
        limit: NextStart::LIMIT,
        reason: StartFailure::from(reason),
        state,
    }))
}

const NEVER_SENT: &str = "c.state='working' AND c.review_admission='initial' AND c.review_source IS NULL
    AND c.answer='' AND c.continuation_ref IS NULL
    AND NOT EXISTS (SELECT 1 FROM acts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
    AND NOT EXISTS (SELECT 1 FROM thoughts a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
    AND NOT EXISTS (SELECT 1 FROM requests a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
    AND NOT EXISTS (SELECT 1 FROM subagents a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
    AND NOT EXISTS (SELECT 1 FROM compactions a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)
    AND NOT EXISTS (SELECT 1 FROM steers a WHERE a.thread_id=c.thread_id AND a.turn_number=c.turn_number)";

impl Store {
    /// Saves that a start of an assignment failed, and that the next one
    /// waits when the record shows that the prompt never left Lever and the
    /// assignment may still go on. `session` is the one the assignment was to
    /// continue.
    pub(crate) fn start_failed(
        &self,
        child: &str,
        turn: u64,
        session: Option<&str>,
        reason: &StartFailure,
    ) -> Result<NextStart, String> {
        let starts = self
            .conn
            .query_row(
                &format!(
                    "UPDATE tasks AS t SET start_failure=?4,last_start_failed=1
                     WHERE t.child_thread=?1 AND t.child_turn=?2 AND t.state='working' AND t.ended_at IS NULL
                       AND t.stop_scope IS NULL AND NOT t.last_start_failed
                       AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)
                       AND EXISTS (
                         SELECT 1 FROM turns c JOIN threads h ON h.id=c.thread_id
                           JOIN task_groups g ON g.id=t.group_id JOIN threads p ON p.id=g.parent_thread
                          WHERE c.thread_id=?1 AND c.turn_number=?2 AND {NEVER_SENT}
                            AND NOT g.stopped AND NOT h.archived AND NOT h.waits_stopped
                            AND NOT p.archived AND NOT p.waits_stopped
                            AND (?3 IS NULL OR h.harness_session_id=?3))
                     RETURNING starts"
                ),
                params![child, turn as i64, session.filter(|id| !id.is_empty()), reason.as_str()],
                |row| row.get::<_, u32>(0),
            )
            .optional()
            .map_err(|e| format!("could not save the failed start: {e}"))?;
        Ok(match starts {
            Some(starts) if starts < NextStart::LIMIT => NextStart::Waits(starts + 1),
            Some(_) => NextStart::Spent,
            None => NextStart::No,
        })
    }

    /// Counts the start that a task waited for. Whether it may go ahead.
    pub(crate) fn start_again(&self, child: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .execute(
                &format!(
                    "UPDATE tasks AS t SET starts=t.starts+1,last_start_failed=0
                     WHERE t.child_thread=?1 AND t.child_turn=?2 AND t.state='working' AND t.ended_at IS NULL
                       AND t.stop_scope IS NULL AND t.last_start_failed AND t.starts<?3
                       AND EXISTS (SELECT 1 FROM turns c JOIN threads h ON h.id=c.thread_id
                                   WHERE c.thread_id=?1 AND c.turn_number=?2 AND {NEVER_SENT}
                                     AND NOT h.archived AND NOT h.waits_stopped)
                       AND (EXISTS (SELECT 1 FROM promotions WHERE child_thread=?1)
                         OR EXISTS (SELECT 1 FROM task_groups g JOIN threads p ON p.id=g.parent_thread
                                    WHERE g.id=t.group_id AND NOT g.stopped AND NOT p.archived AND NOT p.waits_stopped))"
                ),
                params![child, turn as i64, NextStart::LIMIT],
            )
            .map(|changed| changed == 1)
            .map_err(|e| format!("could not save the next start: {e}"))
    }
}
