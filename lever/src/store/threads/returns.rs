use super::{FinishedTask, NewNotice, NoteRecord, RunningTasks, Store, TASK_COLUMNS, TaskReturn, UntoldTask};
use crate::sys;
use crowbar_protocol::lever::NotePlace;
use rusqlite::types::{FromSql, FromSqlError, FromSqlResult, ValueRef};
use rusqlite::{OptionalExtension, params};

pub(super) const TO_REPORT: &str = "t.id IN (SELECT task FROM task_arrivals WHERE task=t.id AND arrival='next')";

pub(super) const STILL_REPORTS: &str = "EXISTS (SELECT 1 FROM tasks r JOIN task_arrivals a ON a.task=r.id
    WHERE r.group_id=g.id AND a.arrival IN ('next','later'))";

pub(super) const HELD_RESULTS: &str = "task_groups h CROSS JOIN tasks m ON m.group_id=h.id
    CROSS JOIN task_arrivals a ON a.task=m.id
    WHERE h.parent_thread=t.id AND h.delivery='held' AND NOT h.stopped AND h.recovery_version>0
      AND (t.session_instance IS NULL OR t.session_instance=t.harness_instance)
      AND m.ended_at IS NOT NULL AND m.state<>'refused' AND a.arrival='on-hold'
      AND (EXISTS (SELECT 1 FROM resumable_tasks r WHERE r.task=m.id)
           OR NOT EXISTS (SELECT 1 FROM tasks o WHERE o.group_id=h.id AND o.ended_at IS NULL
                          AND NOT EXISTS (SELECT 1 FROM waiting_tasks w WHERE w.task=o.id)))";

pub(super) const OWNER_ENDED: &str =
    "NOT EXISTS (SELECT 1 FROM tasks owner WHERE owner.id=h.within_task AND owner.ended_at IS NULL)";

pub(super) const CHOICE_CAN_STAND: &str = "t.person_chose AND t.state<>'done'
    AND (t.ended_at IS NOT NULL OR t.stop_scope IS NOT NULL OR EXISTS (
        SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.turn_number=t.child_turn
          AND c.state NOT IN ('working','done')))";

pub(super) const HOLD_RETURNS: &str = "on_hold=1,delivery=CASE delivery WHEN 'ready' THEN 'held' ELSE delivery END
    WHERE delivery IN ('collecting','ready','held')";

const TO_TELL: &str = "t.ended_at IS NOT NULL AND t.read_turn IS NULL AND t.notice_turn IS NULL AND t.state<>'refused'
    AND t.id IN (SELECT task FROM task_arrivals WHERE task=t.id AND arrival NOT IN ('arrived','never'))";

const SAME_ORIGIN: &str = "(SELECT goal FROM goal_group_origins WHERE group_id=g.id)
    IS (SELECT goal FROM goal_turns WHERE thread=?1 AND turn=?2)
    AND NOT EXISTS (SELECT 1 FROM goal_group_origins w JOIN goal_revisions r ON r.goal=w.goal AND r.revision>w.revision
        WHERE w.group_id=g.id AND (r.state IN ('stopped','finished') OR r.action='correct'))
    AND NOT EXISTS (SELECT 1 FROM goal_turns w JOIN goal_revisions r ON r.goal=w.goal AND r.revision>w.revision
        WHERE w.thread=?1 AND w.turn=?2 AND (r.state IN ('stopped','finished') OR r.action='correct'))";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Arrival {
    Arrived,
    Next,
    Later,
    OnHold,
    Never,
}

impl FromSql for Arrival {
    fn column_result(value: ValueRef<'_>) -> FromSqlResult<Self> {
        Ok(match value.as_str()? {
            "arrived" => Self::Arrived,
            "next" => Self::Next,
            "later" => Self::Later,
            "on-hold" => Self::OnHold,
            "never" => Self::Never,
            _ => return Err(FromSqlError::InvalidType),
        })
    }
}

pub(crate) struct ResultRead {
    pub group: String,
    pub report: Option<TaskReturn>,
    pub ended: Vec<FinishedTask>,
}

impl Store {
    pub(crate) fn untold_tasks(&self, parent: &str, turn: u64) -> Result<Vec<UntoldTask>, String> {
        let failed = |e| format!("could not read results to announce: {e}");
        self.conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},g.note_input IS NOT NULL AS protected_brief
                 FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 WHERE g.parent_thread=?1 AND {SAME_ORIGIN} AND {TO_TELL}
                   AND g.id NOT IN (SELECT id FROM paused_groups) ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?
            .query_map(params![parent, turn as i64], |row| {
                Ok(UntoldTask {
                    task: super::task_for_agent(row)?,
                    cwd: row.get("work_folder")?,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn tasks_still_running(&self, parent: &str, group: Option<&str>) -> Result<RunningTasks, String> {
        self.count_running_tasks(parent, group, None)
    }

    pub(crate) fn running_for_notice(&self, parent: &str, turn: u64) -> Result<RunningTasks, String> {
        self.count_running_tasks(parent, None, Some(turn))
    }

    fn count_running_tasks(
        &self,
        parent: &str,
        group: Option<&str>,
        turn: Option<u64>,
    ) -> Result<RunningTasks, String> {
        self.conn
            .query_row(
                &format!(
                    "SELECT count(*) FILTER (WHERE w.task IS NULL AND f.task IS NULL),
                        count(*) FILTER (WHERE w.task IS NOT NULL AND f.task IS NULL), count(f.task)
                 FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 LEFT JOIN waiting_tasks w ON w.task=t.id LEFT JOIN fleet_outbox f ON f.task=t.id
                 WHERE g.parent_thread=?1 AND (?2 IS NULL OR ({SAME_ORIGIN}))
                   AND (?3 IS NULL OR g.id=?3) AND t.ended_at IS NULL
                   AND (t.id IN (SELECT task FROM task_arrivals WHERE task=t.id AND arrival<>'never')
                        OR f.task IS NOT NULL AND t.stop_scope IS NOT NULL AND NOT (f.summary->>'$.independent'))"
                ),
                params![parent, turn.map(|turn| turn as i64), group],
                |row| {
                    Ok(RunningTasks {
                        working: row.get::<_, i64>(0)? as usize,
                        waiting: row.get::<_, i64>(1)? as usize,
                        paired: row.get::<_, i64>(2)? as usize,
                    })
                },
            )
            .map_err(|e| format!("could not count running tasks: {e}"))
    }

    pub(crate) fn results_read(&self, group: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks t JOIN task_arrivals a ON a.task=t.id
                   WHERE t.group_id=?1 AND a.arrival='arrived' AND t.return_turn IS NULL)",
                [group],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check which results were read: {e}"))
    }

    pub(crate) fn record_notice(&self, notice: &NewNotice<'_>, now: i64) -> Result<NoteRecord, String> {
        self.save_text(Some(notice.thread))?;
        let failed = |e| format!("could not record what the parent was told: {e}");
        self.all_or_none("record what the parent was told", || {
            for (task, child_turn) in notice.tasks {
                self.conn
                    .execute(
                        "UPDATE tasks SET notice_turn=?3 WHERE id=?1 AND child_turn IS ?2 AND ended_at IS NOT NULL",
                        params![task, child_turn.map(|n| n as i64), notice.turn as i64],
                    )
                    .map_err(failed)?;
            }
            let order = self.next_activity_seq(notice.thread)?;
            let id = format!("note-{}", sys::random_hex(6));
            let at = self
                .conn
                .query_row(
                    "INSERT INTO notes (id,thread_id,turn_number,raw_json,plain_text,seq,activity_seq,at)
                     SELECT ?1,?2,?3,?4,?5,(SELECT COALESCE(MAX(seq),0)+1 FROM notes WHERE thread_id=?2),?6,
                            reply_bytes
                     FROM live_turns WHERE thread_id=?2 AND turn_number=?3 RETURNING at",
                    params![
                        id,
                        notice.thread,
                        notice.turn as i64,
                        serde_json::Value::from(notice.said).to_string(),
                        notice.note,
                        order
                    ],
                    |row| row.get::<_, i64>(0),
                )
                .map_err(failed)?;
            self.touch_thread(notice.thread, now)?;
            Ok(NoteRecord {
                id,
                text: notice.note.to_owned(),
                told: Some(NotePlace {
                    at: at as u64,
                    order: order as u64,
                }),
                progress: false,
            })
        })
    }

    pub(crate) fn heard_of(&self, parent: &str, turn: u64, work: &[&str]) -> Result<(), String> {
        let work = serde_json::to_string(work).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE task_groups SET heard_turn=?2 WHERE parent_thread=?1 AND id IN (
                    SELECT value FROM json_each(?3)
                    UNION SELECT group_id FROM tasks WHERE id IN (SELECT value FROM json_each(?3)))",
                params![parent, turn as i64, work],
            )
            .map(drop)
            .map_err(|e| format!("could not record what the parent heard of: {e}"))
    }

    pub(super) fn stopped_by_parent(&self, group: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE task_groups SET heard_turn=(SELECT turn_number FROM thread_activity WHERE thread_id=parent_thread)
                 WHERE id=?1",
                [group],
            )
            .map(drop)
            .map_err(|e| format!("could not record that the parent stopped its work: {e}"))
    }

    pub(crate) fn result_read(
        &self,
        parent: &str,
        task: &str,
        turn: u64,
        arrives: bool,
        now: i64,
    ) -> Result<Option<ResultRead>, String> {
        self.all_or_none("record that the parent read a result", || {
            if !arrives {
                return Ok(None);
            }
            let read: Option<(String, bool)> = self
                .conn
                .query_row(
                    &format!(
                        "UPDATE tasks SET read_turn=?2 WHERE id=?3 AND ended_at IS NOT NULL
                       AND return_turn IS NULL AND read_turn IS NULL
                       AND group_id NOT IN (SELECT id FROM paused_groups)
                       AND group_id IN (SELECT g.id FROM task_groups g WHERE g.parent_thread=?1 AND {SAME_ORIGIN}
                         AND NOT EXISTS (SELECT 1 FROM tasks w WHERE w.id=g.within_task AND w.ended_at IS NULL
                           AND w.child_turn<>?2))
                     RETURNING group_id,state='interrupted'"
                    ),
                    params![parent, turn as i64, task],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .optional()
                .map_err(|e| format!("could not record that the parent read a result: {e}"))?;
            let Some((group, interrupted)) = read else {
                return Ok(None);
            };
            let ended = if interrupted {
                self.end_what_waits_for_read_work(now)?
            } else {
                Vec::new()
            };
            self.close_heard_group(&group)?;
            let released: bool = self
                .conn
                .query_row(
                    "SELECT EXISTS (SELECT 1 FROM released_groups WHERE id=?1)",
                    [&group],
                    |row| row.get(0),
                )
                .map_err(|e| format!("could not check what the interrupted work still holds: {e}"))?;
            let report = if released {
                self.report_of(parent, &group)?
            } else {
                None
            };
            Ok(Some(ResultRead { group, report, ended }))
        })
    }

    pub(crate) fn close_heard_group(&self, group: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE task_groups AS g SET delivery='manual' WHERE id=?1 AND delivery IN ('ready','held')
                   AND NOT EXISTS (SELECT 1 FROM tasks t JOIN task_arrivals a ON a.task=t.id
                       WHERE t.group_id=g.id AND t.state<>'refused' AND a.arrival<>'arrived')",
                [group],
            )
            .map(drop)
            .map_err(|e| format!("could not close a group whose results were read: {e}"))
    }
}
