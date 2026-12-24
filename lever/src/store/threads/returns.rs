use super::{NewNotice, NoteRecord, Store, TASK_COLUMNS, UntoldTask, task_summary};
use crate::sys;
use crowbar_protocol::lever::NotePlace;
use rusqlite::{OptionalExtension, params};

pub(super) const TO_REPORT: &str = "t.ended_at IS NOT NULL AND t.return_turn IS NULL AND t.read_turn IS NULL
    AND NOT g.stopped AND CASE g.report
        WHEN 'each' THEN t.state<>'refused' AND (g.delivery='ready'
            OR g.delivery IN ('collecting','held') AND NOT g.on_hold AND t.state<>'interrupted')
        ELSE g.delivery='ready' END";

pub(super) const STILL_REPORTS: &str = "(g.delivery IN ('collecting','ready') OR g.delivery='held' AND g.report='each'
    AND EXISTS (SELECT 1 FROM tasks r WHERE r.group_id=g.id AND r.state NOT IN ('interrupted','refused')
        AND r.return_turn IS NULL AND r.read_turn IS NULL AND (r.ended_at IS NULL OR NOT g.on_hold)))";

pub(super) const HOLD_RETURNS: &str = "on_hold=1,delivery=CASE delivery WHEN 'ready' THEN 'held' ELSE delivery END
    WHERE delivery IN ('collecting','ready','held')";

const TO_TELL: &str = "t.ended_at IS NOT NULL AND t.return_turn IS NULL AND t.read_turn IS NULL
    AND t.notice_turn IS NULL AND t.state<>'refused' AND NOT g.stopped
    AND g.delivery IN ('collecting','ready','held')";

impl Store {
    pub(crate) fn untold_tasks(&self, parent: &str) -> Result<Vec<UntoldTask>, String> {
        let failed = |e| format!("could not read results to announce: {e}");
        self.conn
            .prepare(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS} FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 WHERE g.parent_thread=?1 AND {TO_TELL} ORDER BY g.seq,t.position"
            ))
            .map_err(failed)?
            .query_map([parent], |row| {
                Ok(UntoldTask {
                    task: task_summary(row)?,
                    cwd: row.get("work_folder")?,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn tasks_still_running(&self, parent: &str, group: Option<&str>) -> Result<usize, String> {
        self.conn
            .query_row(
                "SELECT count(*) FROM task_groups g JOIN tasks t ON t.group_id=g.id
                 WHERE g.parent_thread=?1 AND (?2 IS NULL OR g.id=?2) AND NOT g.stopped
                   AND g.delivery IN ('collecting','held') AND t.ended_at IS NULL",
                params![parent, group],
                |row| row.get::<_, i64>(0),
            )
            .map(|count| count as usize)
            .map_err(|e| format!("could not count running tasks: {e}"))
    }

    pub(crate) fn results_read(&self, group: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE group_id=?1 AND read_turn IS NOT NULL)",
                [group],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check which results were read: {e}"))
    }

    pub(crate) fn record_notice(&self, notice: &NewNotice<'_>, now: i64) -> Result<NoteRecord, String> {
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
                            length(CAST(answer AS BLOB))
                     FROM turns WHERE thread_id=?2 AND turn_number=?3 RETURNING at",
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
            })
        })
    }

    pub(crate) fn result_read(&self, parent: &str, task: &str, turn: u64) -> Result<Option<String>, String> {
        self.all_or_none("record that the parent read a result", || {
            let group: Option<String> = self
                .conn
                .query_row(
                    "UPDATE tasks SET read_turn=?3 WHERE id=?2 AND ended_at IS NOT NULL
                       AND return_turn IS NULL AND read_turn IS NULL
                       AND group_id IN (SELECT id FROM task_groups WHERE parent_thread=?1)
                     RETURNING group_id",
                    params![parent, task, turn as i64],
                    |row| row.get(0),
                )
                .optional()
                .map_err(|e| format!("could not record that the parent read a result: {e}"))?;
            if let Some(group) = &group {
                self.close_heard_group(group)?;
            }
            Ok(group)
        })
    }

    pub(crate) fn close_heard_group(&self, group: &str) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE task_groups AS g SET delivery='manual' WHERE id=?1 AND delivery IN ('ready','held')
                   AND NOT EXISTS (SELECT 1 FROM tasks t WHERE t.group_id=g.id AND t.state<>'refused'
                       AND (t.return_turn IS NULL AND t.read_turn IS NULL
                         OR g.delivery='held' AND t.state='interrupted'))",
                [group],
            )
            .map(drop)
            .map_err(|e| format!("could not close a group whose results were read: {e}"))
    }
}
