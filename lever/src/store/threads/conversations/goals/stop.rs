use super::{ProjectError, Store};
use crate::store::GoalStop;
use crowbar_protocol::lever::{GoalScope, QueuedState, TaskChild};
use rusqlite::params;
use std::collections::HashSet;

const WORK: &str = "WITH since AS (
    SELECT coalesce(max(CASE WHEN action='correct' THEN revision ELSE revision+1 END),1) AS first
    FROM goal_revisions WHERE goal=?1 AND revision<=?2 AND (state IN ('stopped','finished') OR action='correct')),
    work AS (
    SELECT id,thread,turn,assignment FROM goal_turns WHERE goal=?1
      AND revision BETWEEN (SELECT first FROM since) AND ?2),
    waiting AS (
        SELECT id,thread_id FROM queued WHERE state='queued'
          AND (goal=?1 AND goal_revision BETWEEN (SELECT first FROM since) AND ?2
               OR goal_source IN (SELECT id FROM work))),
    groups AS (
        SELECT g.id,g.parent_thread FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id
        WHERE w.goal=?1 AND w.revision BETWEEN (SELECT first FROM since) AND ?2 AND NOT g.stopped
          AND NOT EXISTS (SELECT 1 FROM tasks t JOIN fleet_inbox i ON i.task=t.id WHERE t.group_id=g.id)
          AND (g.delivery IN ('collecting','ready','held') OR g.id IN (SELECT id FROM paused_groups) OR EXISTS (
            SELECT 1 FROM tasks t WHERE t.group_id=g.id AND t.ended_at IS NULL AND t.stop_scope IS NULL
              AND t.id NOT IN (SELECT task FROM fleet_outbox WHERE summary->>'$.independent')
              AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread))))";

impl Store {
    pub(super) fn person_waits_on_goal(&self, goal: &str, revision: u64) -> Result<bool, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(&format!(
                "{WORK} SELECT 1 FROM waiting w JOIN queued q ON q.id=w.id WHERE q.from_person"
            ))?
            .exists(params![goal, revision as i64])?)
    }

    pub(super) fn goal_scope(&self, goal: &str, revision: u64) -> Result<Option<Box<GoalScope>>, ProjectError> {
        let scope = self
            .conn
            .prepare_cached(&format!(
                "{WORK}, attached AS (
                SELECT t.id,coalesce(t.child_thread,f.summary->>'$.child.thread') AS child_thread
                FROM groups g JOIN tasks t ON t.group_id=g.id LEFT JOIN fleet_outbox f ON f.task=t.id
                WHERE t.ended_at IS NULL AND t.stop_scope IS NULL AND NOT coalesce(f.summary->>'$.independent',0)
                  AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread)),
             working AS (
                SELECT id FROM attached WHERE child_thread IS NOT NULL
                UNION
                SELECT w.assignment FROM work w JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
                WHERE w.assignment IS NOT NULL AND t.state='working'),
             direct AS (
                SELECT w.turn FROM work w JOIN turns t ON t.thread_id=w.thread AND t.turn_number=w.turn
                WHERE w.assignment IS NULL AND t.state='working')
             SELECT max(turn),
                    (SELECT count(*) FROM waiting),
                    (SELECT count(*) FROM groups),
                    (SELECT count(*) FROM working),
                    (SELECT count(*) FROM attached WHERE child_thread IS NULL),
                    (SELECT count(*) FROM waits WHERE held IS NOT 'passed' AND goal_source IN (SELECT id FROM work)),
                    (SELECT count(*) FROM groups g WHERE EXISTS (
                        SELECT 1 FROM tasks t JOIN task_arrivals a ON a.task=t.id
                         WHERE t.group_id=g.id AND t.ended_at IS NOT NULL AND t.state<>'refused'
                           AND a.arrival IN ('next','on-hold'))),
                    (SELECT count(*) FROM work w JOIN pending_root_asks a ON a.thread_id=w.thread AND a.turn_number=w.turn) +
                    (SELECT count(*) FROM work w JOIN acts a ON a.thread_id=w.thread AND a.turn_number=w.turn
                       WHERE a.state='background') +
                    (SELECT count(*) FROM work w JOIN subagents s ON s.thread_id=w.thread AND s.owner_turn=w.turn
                       JOIN subagent_acts a ON a.subagent_id=s.id WHERE a.state='background') +
                    (SELECT count(*) FROM work w JOIN subagents s ON s.thread_id=w.thread AND s.owner_turn=w.turn
                       WHERE s.state='working'),
                    nullif(min(turn),max(turn))
             FROM direct"
            ))?
            .query_row(params![goal, revision as i64], |row| {
                Ok(GoalScope {
                    turn: row.get::<_, Option<i64>>(0)?.map(|turn| turn as u64),
                    waiting_turn: row.get::<_, Option<i64>>(8)?.map(|turn| turn as u64),
                    queued: row.get::<_, i64>(1)? as u64,
                    groups: row.get::<_, i64>(2)? as u64,
                    working: row.get::<_, i64>(3)? as u64,
                    starting: row.get::<_, i64>(4)? as u64,
                    waits: row.get::<_, i64>(5)? as u64,
                    reports: row.get::<_, i64>(6)? as u64,
                    background: row.get::<_, i64>(7)? as u64,
                    project_actions: 0,
                })
            })?;
        Ok((scope != GoalScope::default()).then(|| Box::new(scope)))
    }

    pub(super) fn pending_goal_stops(&self, goal: &str) -> Result<Vec<String>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT DISTINCT g.parent_thread FROM goal_group_origins w JOIN task_groups g ON g.id=w.group_id
                 JOIN tasks t ON t.group_id=g.id JOIN fleet_outbox f ON f.task=t.id
                 WHERE w.goal=?1 AND t.ended_at IS NULL AND NOT (f.summary->>'$.independent')
                   AND (t.stop_scope IS NOT NULL OR f.summary->>'$.state'='stopping')
                 ORDER BY g.parent_thread",
            )?
            .query_map([goal], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(super) fn clear_goal_asks(&self, goal: &str, revision: u64) -> Result<(), ProjectError> {
        self.delete_root_asks(
            &format!("(thread_id,turn_number) IN ({WORK} SELECT thread,turn FROM work)"),
            params![goal, revision as i64],
        )
        .map_err(ProjectError::Storage)?;
        Ok(())
    }

    pub(super) fn stop_goal_work(&self, goal: &str, revision: u64, now: i64) -> Result<GoalStop, ProjectError> {
        let turns = self
            .conn
            .prepare_cached(&format!("{WORK} SELECT thread,turn FROM work ORDER BY thread,turn"))?
            .query_map(params![goal, revision as i64], |row| {
                Ok(TaskChild {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        for child in &turns {
            self.mark_turn_stopping(&child.thread, child.turn)
                .map_err(ProjectError::Storage)?;
        }
        let helpers = self
            .conn
            .prepare_cached(&format!(
                "{WORK} SELECT s.id FROM work w JOIN subagents s ON s.thread_id=w.thread AND s.owner_turn=w.turn
                 WHERE s.state='working'"
            ))?
            .query_map(params![goal, revision as i64], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        for id in helpers {
            self.mark_subagent_stopping(&id, true).map_err(ProjectError::Storage)?;
        }
        let groups = self
            .conn
            .prepare_cached(&format!("{WORK} SELECT parent_thread,id FROM groups"))?
            .query_map(params![goal, revision as i64], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<Vec<(String, String)>>>()?;
        for (_, group) in &groups {
            self.conn.execute(
                "UPDATE task_groups SET delivery='suppressed',report_only_stop=0,stopped=1,needs_decision=0
                 WHERE id=?1 AND delivery<>'delivered'",
                [group],
            )?;
            self.stop_group_assignments(group, false, now)
                .map_err(ProjectError::Storage)?;
        }
        let mut tasks = Vec::new();
        for (owner, group) in &groups {
            for task in self.group_tasks(owner, group).map_err(ProjectError::Storage)? {
                tasks.push((owner.clone(), task));
            }
        }
        let ids = self
            .conn
            .prepare_cached(&format!(
                "{WORK} UPDATE waits SET held='goal',held_at=?3,pending=NULL
             WHERE held IS NOT 'passed' AND goal_source IN (SELECT id FROM work) RETURNING id"
            ))?
            .query_map(params![goal, revision as i64, now], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<String>>>()?;
        let mut waits = Vec::new();
        for id in ids {
            if let Some(wait) = self.wait(&id).map_err(ProjectError::Storage)? {
                waits.push(wait);
            }
        }
        self.clear_goal_asks(goal, revision)?;
        let mut queued = Vec::new();
        let mut query = self
            .conn
            .prepare_cached(&format!("{WORK} SELECT DISTINCT thread_id FROM waiting"))?;
        for thread in query.query_map(params![goal, revision as i64], |row| row.get::<_, String>(0))? {
            let thread = thread?;
            let messages = self.queued_of(&thread, false).map_err(ProjectError::Storage)?;
            queued.push((thread, messages));
        }
        let dropped = self
            .conn
            .prepare_cached(&format!(
                "{WORK} UPDATE queued SET state='dropped' WHERE id IN (SELECT id FROM waiting) RETURNING id"
            ))?
            .query_map(params![goal, revision as i64], |row| row.get(0))?
            .collect::<rusqlite::Result<HashSet<String>>>()?;
        for (_, messages) in &mut queued {
            messages.retain(|(_, item)| dropped.contains(&item.id));
            for (_, item) in messages {
                item.state = QueuedState::Dropped;
            }
        }
        Ok(GoalStop {
            turns,
            groups,
            tasks,
            waits,
            queued,
        })
    }
}
