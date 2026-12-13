use super::{NewThread, ReviewResult, ReviewReturn, Store, TASK_COLUMNS, TurnOrigin, task_summary};
use crate::harness::ReviewSession;
use crate::sys;
use crowbar_protocol::lever::{ReviewReceipt, ReviewRequest, TaskSummary};
use rusqlite::{OptionalExtension, params};
use sha2::{Digest, Sha256};

fn request_hash(request: &ReviewRequest) -> String {
    let mut hash = Sha256::new();
    for field in [&request.instance, &request.model, &request.effort, &request.brief] {
        hash.update((field.len() as u64).to_le_bytes());
        hash.update(field);
    }
    format!("{:x}", hash.finalize())
}

impl Store {
    pub(crate) fn prior_review(&self, request: &ReviewRequest) -> Result<Option<(ReviewReceipt, bool)>, String> {
        self.conn
            .query_row(
                "SELECT g.id,t.id,t.child_thread,g.request_hash FROM task_groups g JOIN tasks t ON t.group_id=g.id
             WHERE g.parent_thread=?1 AND g.parent_turn=?2 AND g.caller_key=?3 AND t.position=0",
                params![request.thread, request.turn as i64, request.key],
                |row| {
                    Ok((
                        ReviewReceipt {
                            thread: request.thread.clone(),
                            turn: request.turn,
                            key: request.key.clone(),
                            group: row.get(0)?,
                            task: row.get(1)?,
                            child: row.get(2)?,
                        },
                        row.get::<_, String>(3)? == request_hash(request),
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not read the review receipt: {e}"))
    }

    pub(crate) fn review_busy(&self, thread: &str, except: Option<&str>) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM task_groups g JOIN tasks t ON t.group_id=g.id
             WHERE g.parent_thread=?1 AND (?2 IS NULL OR t.child_thread IS NOT ?2)
               AND (t.ended_at IS NULL
                 OR EXISTS (SELECT 1 FROM turns c WHERE c.thread_id=t.child_thread AND c.state='working')
                 OR EXISTS (SELECT 1 FROM queued q WHERE q.thread_id=t.child_thread AND q.state IN ('queued','steering','confirming'))))",
                params![thread, except],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not check the parent's tasks: {e}"))
    }

    pub(crate) fn review_session(&self, thread: &str, instance: &str) -> Result<Option<ReviewSession>, String> {
        self.conn
            .query_row(
                "SELECT instance,model,effort,cwd,access FROM tasks WHERE child_thread=?1",
                [thread],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        ReviewSession {
                            model: row.get(1)?,
                            effort: row.get(2)?,
                            cwd: row.get(3)?,
                        },
                        row.get::<_, String>(4)?,
                    ))
                },
            )
            .optional()
            .map_err(|e| format!("could not check the review assignment: {e}"))?
            .map(|(id, session, access)| {
                if id != instance || access != crate::harness::REVIEW_ACCESS.id() {
                    return Err("The harness or access does not match the review.".into());
                }
                Ok(session)
            })
            .transpose()
    }

    pub(crate) fn begin_review(
        &self,
        request: &ReviewRequest,
        child: &str,
        thread: NewThread<'_>,
        now: i64,
    ) -> Result<(String, TaskSummary), String> {
        let group = format!("g-{}", sys::random_hex(12));
        let task = format!("task-{}", sys::random_hex(12));
        self.all_or_none("record the review", || {
            if self.review_busy(&request.thread, None)? || self.task_parent(&request.thread)?.is_some() {
                return Err("This parent cannot take another review.".into());
            }
            self.conn.execute(
                "INSERT INTO task_groups (id,parent_thread,parent_turn,caller_key,request_hash,delivery,created_at)
                 SELECT ?1,?2,?3,?4,?5,CASE WHEN waits_stopped THEN 'suppressed' ELSE 'collecting' END,?6
                 FROM threads WHERE id=?2 AND archived=0",
                params![group, request.thread, request.turn as i64, request.key, request_hash(request), now],
            ).map_err(|e| format!("could not save the review group: {e}"))?;
            self.create_thread(child, &thread, now)?;
            self.set_thread_model(child, &request.model, now)?;
            self.set_thread_effort(child, Some(&request.effort), now)?;
            let turn = self.create_turn(child, &request.brief, None, None, now)?;
            self.conn.execute(
                "INSERT INTO tasks (id,group_id,position,instance,model,effort,cwd,access,state,created_at,child_thread,child_turn)
                 VALUES (?1,?2,0,?3,?4,?5,?6,?7,'working',?8,?9,?10)",
                params![
                    task, group, request.instance, request.model, request.effort, thread.cwd, thread.mode, now, child, turn as i64
                ],
            ).map_err(|e| format!("could not save the review task: {e}"))?;
            self.task_for_child(child)?.ok_or_else(|| "The review has no child.".into())
        })
    }

    pub(super) fn finish_review_group(&self, parent: &str, task: &TaskSummary) -> Result<Option<ReviewReturn>, String> {
        self.conn
            .query_row(
                "UPDATE task_groups SET delivery='ready'
                 WHERE id=?1 AND delivery='collecting'
                   AND NOT EXISTS (SELECT 1 FROM tasks WHERE group_id=?1 AND ended_at IS NULL)
                 RETURNING (SELECT harness_instance FROM threads WHERE id=?2), (SELECT cwd FROM tasks WHERE id=?3)",
                params![task.group, parent, task.id],
                |row| {
                    Ok(ReviewReturn {
                        parent: parent.into(),
                        turn: task.turn,
                        group: task.group.clone(),
                        instance: row.get(0)?,
                        cwd: row.get(1)?,
                    })
                },
            )
            .optional()
            .map_err(|e| format!("could not mark the review ready: {e}"))
    }

    pub(crate) fn review_results(&self, target: &ReviewReturn) -> Result<Vec<ReviewResult>, String> {
        self.results_for(&target.parent, Some(&target.group), None)
    }

    pub(crate) fn task_result(&self, parent: &str, task: &str) -> Result<Option<ReviewResult>, String> {
        self.results_for(parent, None, Some(task)).map(|mut rows| rows.pop())
    }

    fn results_for(&self, parent: &str, group: Option<&str>, task: Option<&str>) -> Result<Vec<ReviewResult>, String> {
        const LIMIT: usize = 4096;
        let failed = |e| format!("could not read the review results: {e}");
        let mut statement = self
            .conn
            .prepare(&format!(
                "SELECT g.parent_thread,{TASK_COLUMNS},
                    CASE WHEN t.state='done' AND c.state='done' THEN substr(CAST(c.answer AS BLOB),1,?3) END
             FROM task_groups g JOIN tasks t ON t.group_id=g.id
             LEFT JOIN turns c ON c.thread_id=t.child_thread AND c.turn_number=t.child_turn
             WHERE g.parent_thread=?2 AND ((g.id=?1 AND g.delivery='ready')
                OR (t.id=?4 AND t.cwd=(SELECT cwd FROM threads WHERE id=?2)))
             ORDER BY t.position"
            ))
            .map_err(failed)?;
        statement
            .query_map(params![group, parent, LIMIT as i64 + 1, task], |row| {
                let bytes = row.get::<_, Option<Vec<u8>>>(14)?;
                let truncated = bytes.as_ref().is_some_and(|b| b.len() > LIMIT);
                let answer = bytes.map(|bytes| {
                    let text = String::from_utf8_lossy(&bytes);
                    text[..text.floor_char_boundary(LIMIT)].to_owned()
                });
                let mut task = task_summary(row)?;
                task.error = None;
                Ok(ReviewResult {
                    task,
                    answer,
                    truncated,
                })
            })
            .map_err(failed)?
            .collect::<Result<_, _>>()
            .map_err(failed)
    }

    pub(crate) fn hold_review(&self, target: &ReviewReturn) -> Result<(), String> {
        self.conn
            .execute(
                "UPDATE task_groups SET delivery='held' WHERE id=?1 AND parent_thread=?2 AND delivery='ready'",
                params![target.group, target.parent],
            )
            .map(|_| ())
            .map_err(|e| format!("could not hold the review: {e}"))
    }

    pub(crate) fn begin_result_turn(&self, target: &ReviewReturn, message: &str, now: i64) -> Result<u64, String> {
        self.all_or_none("return the review", || {
            let turn = self.create_turn(&target.parent, message, None, Some(TurnOrigin::TaskResult), now)?;
            let claimed = self.conn.execute(
                "UPDATE task_groups SET delivery='delivered',return_turn=?3
                 WHERE id=?1 AND parent_thread=?2 AND delivery='ready' AND return_turn IS NULL
                   AND EXISTS (SELECT 1 FROM threads p WHERE p.id=?2 AND p.archived=0 AND p.waits_stopped=0
                       AND p.harness_instance IS ?4 AND NOT EXISTS (
                         SELECT 1 FROM tasks t WHERE t.group_id=?1 AND (t.cwd<>p.cwd OR t.ended_at IS NULL)))
                   AND NOT EXISTS (SELECT 1 FROM queued WHERE thread_id=?2 AND state IN ('queued','steering','confirming'))
                   AND NOT EXISTS (SELECT 1 FROM turns WHERE thread_id=?2 AND state='working' AND turn_number<>?3)",
                params![target.group, target.parent, turn as i64, target.instance],
            ).map_err(|e| format!("could not claim the review: {e}"))?;
            if claimed != 1 {
                return Err("The review is no longer ready to return.".into());
            }
            Ok(turn)
        })
    }
}
