use super::{NewThread, Store};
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
                 VALUES (?1,?2,?3,?4,?5,'manual',?6)",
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
}
