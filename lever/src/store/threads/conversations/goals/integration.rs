use super::{ProjectError, STALE, Store, UNAVAILABLE};
use crate::project::recovery::integration::RECENT_APPLICATIONS;
use crowbar_protocol::lever::{GoalState, GoalWork, IntegrationGoal};
use rusqlite::{OptionalExtension, params};

impl Store {
    fn group_goal(&self, group: &str) -> Result<Option<GoalWork>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached("SELECT goal,revision FROM goal_group_origins WHERE group_id=?1")?
            .query_row([group], |row| {
                Ok(GoalWork {
                    goal: row.get(0)?,
                    expected_revision: row.get::<_, i64>(1)? as u64,
                })
            })
            .optional()?)
    }

    pub(crate) fn version_goal(&self, project: &str, group: &str) -> Result<Option<IntegrationGoal>, ProjectError> {
        let Some(origin) = self.group_goal(group)? else {
            return Ok(None);
        };
        let mut goal = self.integration_goal(project, &origin.goal)?;
        goal.revision = origin.expected_revision;
        Ok(Some(goal))
    }

    pub(crate) fn goal_alternative(&self, copy: &str) -> Result<Option<(String, String)>, ProjectError> {
        let candidate = self
            .conn
            .prepare_cached(
                "SELECT g.parent_thread,g.id FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 WHERE t.copy IS NOT NULL AND t.copy->>'$.copy_id'=?1 AND t.copy->'$.alternative' IS NOT NULL
                   AND NOT EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread)",
            )?
            .query_row([copy], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))
            .optional()?;
        let Some((thread, group)) = candidate else {
            return Ok(None);
        };
        Ok(self.group_goal(&group)?.map(|_| (thread, group)))
    }

    pub(crate) fn integration_turn(&self, thread: &str, turn: u64) -> Result<Option<GoalWork>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached("SELECT goal,revision FROM goal_turns WHERE thread=?1 AND turn=?2")?
            .query_row(params![thread, turn as i64], |row| {
                Ok(GoalWork {
                    goal: row.get(0)?,
                    expected_revision: row.get::<_, i64>(1)? as u64,
                })
            })
            .optional()?)
    }

    pub(crate) fn copy_goals(&self, copy: &str) -> Result<Vec<Option<GoalWork>>, ProjectError> {
        Ok(self
            .conn
            .prepare_cached(
                "SELECT DISTINCT w.goal,w.revision FROM tasks t LEFT JOIN goal_group_origins w ON w.group_id=t.group_id
                 WHERE t.copy IS NOT NULL AND t.copy->>'$.copy_id'=?1",
            )?
            .query_map([copy], |row| {
                let Some(goal) = row.get::<_, Option<String>>(0)? else {
                    return Ok(None);
                };
                Ok(Some(GoalWork {
                    goal,
                    expected_revision: row.get::<_, i64>(1)? as u64,
                }))
            })?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn has_goal_applications(&self) -> bool {
        self.conn
            .prepare_cached("SELECT 1 FROM goal_integrations")
            .and_then(|mut query| query.exists([]))
            .unwrap_or(true)
    }

    pub(crate) fn goal_application_points(&self, goal: Option<&str>) -> Result<Vec<String>, ProjectError> {
        let mut query = self.conn.prepare_cached(if goal.is_some() {
            "SELECT point FROM goal_integrations WHERE goal=?1 ORDER BY sequence DESC LIMIT ?2"
        } else {
            "SELECT point FROM goal_integrations"
        })?;
        let points = |row: &rusqlite::Row<'_>| row.get(0);
        let rows = match goal {
            Some(goal) => query.query_map(params![goal, RECENT_APPLICATIONS as i64 + 1], points)?,
            None => query.query_map([], points)?,
        };
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn expire_goal_applications(&self, points: &[String]) -> Result<Vec<(String, String)>, ProjectError> {
        let ids = serde_json::to_string(points).map_err(|error| ProjectError::Storage(error.to_string()))?;
        let tx = self.conn.unchecked_transaction()?;
        let owners = tx
            .prepare(
                "SELECT DISTINCT g.project,g.thread FROM goal_integrations i JOIN project_goals g ON g.id=i.goal
                 WHERE i.point IN (SELECT value FROM json_each(?1))",
            )?
            .query_map([&ids], |row| Ok((row.get(0)?, row.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?;
        tx.execute(
            "DELETE FROM goal_integrations WHERE point IN (SELECT value FROM json_each(?1))",
            [ids],
        )?;
        tx.commit()?;
        Ok(owners)
    }

    pub(crate) fn integration_goal(&self, project: &str, id: &str) -> Result<IntegrationGoal, ProjectError> {
        let goal = self
            .conn
            .prepare_cached(
                "SELECT g.thread,g.id,r.revision,r.state,r.text,r.done_when,r.stop_when
             FROM project_goals g JOIN goal_revisions r ON r.goal=g.id
             WHERE g.project=?1 AND g.id=?2 ORDER BY r.revision DESC LIMIT 1",
            )?
            .query_row(params![project, id], |row| {
                let revision = row.get::<_, i64>(2)? as u64;
                Ok(IntegrationGoal {
                    thread: row.get(0)?,
                    goal: row.get(1)?,
                    revision,
                    current_revision: revision,
                    state: GoalState::from(row.get::<_, String>(3)?),
                    text: row.get(4)?,
                    done_when: row.get(5)?,
                    stop_when: row.get(6)?,
                })
            })
            .optional()?
            .ok_or(UNAVAILABLE)?;
        self.goal_idle(project, &goal.thread, false)?;
        Ok(goal)
    }

    pub(crate) fn applied_goal(&self, project: &str, point: &str) -> Result<Option<IntegrationGoal>, ProjectError> {
        let saved = self
            .conn
            .prepare_cached(
                "SELECT i.goal,i.revision FROM goal_integrations i JOIN project_goals g ON g.id=i.goal
             WHERE i.point=?1 AND g.project=?2",
            )?
            .query_row(params![point, project], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)? as u64))
            })
            .optional()?;
        let Some((id, revision)) = saved else { return Ok(None) };
        let mut goal = self.integration_goal(project, &id)?;
        goal.revision = revision;
        Ok(Some(goal))
    }

    pub(crate) fn link_goal_application(
        &self,
        project: &str,
        point: &str,
        goal: &IntegrationGoal,
    ) -> Result<(), ProjectError> {
        self.with_full_sync(|| {
            let tx = self.conn.unchecked_transaction()?;
            if goal.state != GoalState::Open || self.integration_goal(project, &goal.goal)? != *goal {
                return Err(STALE);
            }
            tx.execute(
                "INSERT INTO goal_integrations(point,goal,revision) VALUES(?1,?2,?3)",
                params![point, goal.goal, goal.revision as i64],
            )?;
            tx.commit()?;
            Ok(())
        })
    }
}
