mod continuation;

use super::{GoalTurn, Store, WaitingTask};
use crate::project::ProjectError;
use crowbar_protocol::lever::GoalWork;
use rusqlite::{OptionalExtension, params};

fn failed(error: rusqlite::Error) -> String {
    format!("Could not check which goal owns this work. {error}")
}

impl Store {
    pub(crate) fn goal_owner(&self, thread: &str, turn: u64) -> Result<Option<(String, String)>, String> {
        self.conn
            .prepare_cached(
                "SELECT g.project,g.thread FROM goal_turns w JOIN project_goals g ON g.id=w.goal
             WHERE w.thread=?1 AND w.turn=?2",
            )
            .and_then(|mut query| {
                query
                    .query_row(params![thread, turn as i64], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
            })
            .map_err(failed)
    }

    pub(crate) fn waiting_goal_current(&self, waiting: &WaitingTask) -> Result<bool, String> {
        let origin = self
            .conn
            .prepare_cached(
                "SELECT g.thread, g.project IS ?2 AND r.state='open'
                   AND NOT EXISTS (SELECT 1 FROM goal_revisions later
                     WHERE later.goal=w.goal AND later.revision>w.revision
                       AND (later.state<>'open' OR later.action='correct'))
                 FROM goal_group_origins w JOIN project_goals g ON g.id=w.goal
                 JOIN goal_revisions r ON r.goal=w.goal AND r.revision=w.revision
                 WHERE w.group_id=?1",
            )
            .and_then(|mut query| {
                query
                    .query_row(params![waiting.task.group, waiting.project], |r| {
                        Ok((r.get::<_, String>(0)?, r.get::<_, bool>(1)?))
                    })
                    .optional()
            })
            .map_err(failed)?;
        let Some((thread, open)) = origin else {
            return Ok(true);
        };
        Ok(open && self.lineage(&waiting.parent)?.origin == thread)
    }

    pub(crate) fn check_goal_work(&self, project: &str, thread: &str, work: &GoalWork) -> Result<(), ProjectError> {
        let open = self
            .conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM project_goals g JOIN goal_revisions r ON r.goal=g.id
             WHERE g.project=?1 AND g.thread=?2 AND g.id=?3 AND r.revision=?4 AND r.state='open'
               AND r.revision=(SELECT max(revision) FROM goal_revisions WHERE goal=g.id))",
            )?
            .query_row(
                params![project, thread, work.goal, work.expected_revision as i64],
                |row| row.get::<_, bool>(0),
            )?;
        if open {
            Ok(())
        } else {
            Err(ProjectError::Refused(
                "Check the goal and its current revision before starting work.",
            ))
        }
    }

    pub(crate) fn goal_turn(&self, thread: &str, turn: u64) -> Result<GoalTurn, String> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM goal_revisions r WHERE r.goal=w.goal AND r.revision>w.revision
                   AND (r.state IN ('stopped','finished') OR r.action='correct'))
             FROM goal_turns w WHERE w.thread=?1 AND w.turn=?2",
            )
            .and_then(|mut query| {
                query
                    .query_row(params![thread, turn as i64], |row| row.get(0))
                    .optional()
            })
            .map(|closed| match closed {
                Some(true) => GoalTurn::Closed,
                Some(false) => GoalTurn::Open,
                None => GoalTurn::Unscoped,
            })
            .map_err(failed)
    }

    pub(crate) fn goal_request_declined(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached("SELECT 1 FROM goal_denials WHERE thread_id=?1 AND turn_number=?2")
            .and_then(|mut query| query.exists(params![thread, turn as i64]))
            .map_err(failed)
    }

    pub(in crate::store) fn check_goal_turn(&self, thread: &str, turn: u64) -> Result<(), String> {
        if self.goal_turn(thread, turn)? == GoalTurn::Closed {
            Err("This work belongs to a closed goal revision. Check the goal before starting new work.".into())
        } else {
            Ok(())
        }
    }

    pub(crate) fn working_goal_assignment(&self, thread: &str, turn: u64) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT 1 FROM goal_turns w JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
                 WHERE w.thread=?1 AND w.turn=?2 AND w.assignment IS NOT NULL AND t.state='working'",
            )
            .and_then(|mut query| query.exists(params![thread, turn as i64]))
            .map_err(failed)
    }

    pub(in crate::store) fn bind_message_goal(
        &self,
        thread: &str,
        turn: u64,
        work: Option<&GoalWork>,
        queued: Option<&str>,
        retry: Option<u64>,
    ) -> Result<(), String> {
        if let Some(work) = work {
            self.conn
                .execute(
                    "INSERT INTO goal_turns(thread,turn,goal,revision) VALUES(?1,?2,?3,?4)",
                    params![thread, turn as i64, work.goal, work.expected_revision as i64],
                )
                .map_err(failed)?;
        } else if let Some(id) = queued {
            self.conn
                .execute(
                    "INSERT INTO goal_turns(thread,turn,goal,revision,assignment)
                 SELECT q.thread_id,?2,coalesce(q.goal,w.goal),coalesce(q.goal_revision,w.revision),w.assignment
                 FROM queued q LEFT JOIN goal_turns w ON w.id=q.goal_source
                 WHERE q.thread_id=?1 AND q.id=?3 AND (q.goal IS NOT NULL OR w.id IS NOT NULL)",
                    params![thread, turn as i64, id],
                )
                .map_err(failed)?;
            self.check_goal_turn(thread, turn)?;
        } else if let Some(source) = retry {
            self.inherit_goal(thread, turn, source)?;
            self.check_goal_turn(thread, turn)?;
        }
        Ok(())
    }

    pub(crate) fn queued_goal_access_changed(&self, thread: &str, id: &str) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM queued q WHERE q.thread_id=?1 AND q.id=?2
                    AND (q.goal IS NOT NULL OR q.goal_source IS NOT NULL)
                    AND NOT EXISTS(SELECT 1 FROM threads t WHERE t.id=q.thread_id
                        AND t.mode=q.goal_mode AND t.harness_instance=q.goal_instance))",
            )
            .and_then(|mut query| query.query_row(params![thread, id], |row| row.get(0)))
            .map_err(failed)
    }

    pub(in crate::store) fn bind_queued_goal(&self, thread: &str, source: u64, id: &str) -> Result<(), String> {
        self.check_goal_turn(thread, source)?;
        self.conn
            .execute(
                "UPDATE queued SET goal_source=w.id,goal_mode=t.mode,goal_instance=t.harness_instance
             FROM goal_turns w JOIN threads t ON w.thread=t.id
             WHERE w.thread=?1 AND w.turn=?2 AND queued.thread_id=?1 AND queued.id=?3",
                params![thread, source as i64, id],
            )
            .map_err(failed)?;
        Ok(())
    }

    pub(in crate::store) fn inherit_goal(&self, thread: &str, turn: u64, source: u64) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT INTO goal_turns(thread,turn,goal,revision,assignment)
             SELECT thread,?2,goal,revision,assignment FROM goal_turns WHERE thread=?1 AND turn=?3",
                params![thread, turn as i64, source as i64],
            )
            .map_err(failed)?;
        Ok(())
    }

    pub(crate) fn begin_goal_dispatch(&self, thread: &str, turn: u64) -> Result<(), String> {
        self.check_goal_dispatch(thread, turn)?;
        let updated = self
            .conn
            .execute(
                "UPDATE goal_turns SET dispatch_attempted=1 WHERE thread=?1 AND turn=?2 AND NOT dispatch_attempted
                   AND NOT EXISTS(SELECT 1 FROM goal_revisions r WHERE r.goal=goal_turns.goal AND r.revision>goal_turns.revision
                       AND (r.state IN ('stopped','finished') OR r.action='correct'))
                   AND wake_hold IS NULL AND EXISTS (
                       SELECT 1 FROM turns WHERE thread_id=?1 AND turn_number=?2 AND state='working')",
                params![thread, turn as i64],
            )
            .map_err(failed)?;
        if updated != 1 {
            return Err("Could not confirm that this goal message is waiting to be sent. Check its delivery.".into());
        }
        Ok(())
    }

    pub(super) fn bind_assignment_goal(&self, task: &str) -> Result<(), String> {
        self.inherit_brief_notes(task)?;
        let child = self.conn.query_row(
            "INSERT INTO goal_turns(thread,turn,goal,revision,assignment)
             SELECT t.child_thread,t.child_turn,w.goal,w.revision,t.id FROM tasks t
             JOIN goal_group_origins w ON w.group_id=t.group_id
             WHERE t.id=?1 AND t.child_thread IS NOT NULL AND t.child_thread NOT IN (SELECT child_thread FROM promotions)
               AND NOT EXISTS (SELECT 1 FROM fleet_inbox i WHERE i.task=t.id)
             RETURNING thread",
            [task], |row| row.get::<_, String>(0),
        ).optional().map_err(failed)?;
        if let Some(child) = child
            && let Some((copy, _)) = self.copy_for_thread(&child).map_err(|e| e.message().to_owned())?
        {
            self.conn
                .execute("UPDATE tasks SET goal_copy_id=?2 WHERE id=?1", params![task, copy.id])
                .map_err(failed)?;
        }
        Ok(())
    }

    pub(super) fn release_goal_branch(&self, thread: &str) -> Result<(), String> {
        let mut branch = self.threads_attached_below(&[thread.to_owned()])?;
        branch.insert(thread.to_owned());
        let branch = serde_json::to_string(&branch).map_err(|e| e.to_string())?;
        self.conn
            .execute(
                "UPDATE tasks SET retained_goal_denial=1 WHERE id IN (
                SELECT task FROM declined_assignments WHERE thread_id IN (SELECT value FROM json_each(?1))
             )",
                [&branch],
            )
            .map_err(failed)?;
        self.conn.execute(
            "DELETE FROM goal_turns WHERE assignment IS NOT NULL AND thread IN (SELECT value FROM json_each(?1))
             AND NOT EXISTS(SELECT 1 FROM goal_revisions r WHERE r.goal=goal_turns.goal AND r.revision>goal_turns.revision
                   AND (r.state IN ('stopped','finished') OR r.action='correct'))",
            [branch],
        ).map_err(failed)?;
        Ok(())
    }
}
