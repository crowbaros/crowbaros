mod status;

use super::Store;
use super::order::{HELD_BACK, ready_to_start};
use crate::project::ProjectError;
use crowbar_protocol::lever::ProjectCapacity;
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeMap;

const PROJECT_TASKS: &str = "FROM tasks t CROSS JOIN task_groups g ON g.id=t.group_id
    JOIN threads parent ON parent.id=g.parent_thread
    LEFT JOIN meta b ON b.key='task_project:'||g.id
    WHERE t.ended_at IS NULL AND (b.value=?1 OR b.value IS NULL)";

const ATTACHED: &str = "(t.child_thread IS NOT NULL OR t.id IN (
        SELECT task FROM fleet_outbox WHERE NOT (summary->>'$.independent')))
    AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)";

const YIELDED: &str = "EXISTS (SELECT 1 FROM tasks_waiting_for_delegates WHERE task=t.id)";

fn ready_for_place() -> String {
    let ready = ready_to_start();
    format!(
        "{ready} AND {HELD_BACK}='free'
         AND NOT EXISTS (SELECT 1 FROM start_needs n WHERE n.task=t.id)
         AND NOT EXISTS (SELECT 1 FROM resting_task_copies r WHERE r.task=t.id)"
    )
}

fn failed(error: rusqlite::Error) -> String {
    format!("could not check the project's assignment queue: {error}")
}

impl Store {
    pub(crate) fn delegation_project(&self, thread: &str) -> Result<Option<String>, String> {
        self.project_owner(&self.lineage(thread)?.origin)?
            .ok_or_else(|| failed(rusqlite::Error::QueryReturnedNoRows))
    }

    pub(crate) fn resource_project(&self, thread: &str) -> Result<Option<String>, String> {
        self.project_owner(thread).map(Option::flatten)
    }

    fn project_owner(&self, thread: &str) -> Result<Option<Option<String>>, String> {
        self.conn
            .prepare_cached(
                "SELECT CASE WHEN t.project_choices IS NULL AND t.project_state IN ('chosen','matched','pending')
                             AND p.archive_id IS NULL THEN p.id END
                 FROM threads t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1",
            )
            .and_then(|mut q| q.query_row([thread], |row| row.get(0)).optional())
            .map_err(failed)
    }

    pub(crate) fn check_assignment_project(&self, child: &str, turn: u64) -> Result<(), ProjectError> {
        if !self
            .assignment_project_matches(child, turn)
            .map_err(ProjectError::Storage)?
        {
            return Err(ProjectError::Refused(
                "The parent’s project changed. Give the work again.",
            ));
        }
        Ok(())
    }

    pub(crate) fn assignment_project_matches(&self, child: &str, turn: u64) -> Result<bool, String> {
        let binding: Option<(String, String)> = self
            .conn
            .prepare_cached(
                "SELECT g.parent_thread,b.value FROM tasks t JOIN task_groups g ON g.id=t.group_id
                 JOIN meta b ON b.key='task_project:'||g.id
                 WHERE t.child_thread=?1 AND t.child_turn=?2
                 AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)",
            )
            .and_then(|mut query| {
                query
                    .query_row(params![child, turn as i64], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
            })
            .map_err(failed)?;
        match binding {
            Some((parent, project)) => Ok(self.delegation_project(&parent)?.as_ref() == Some(&project)),
            None => Ok(true),
        }
    }

    pub(super) fn group_project(&self, group: &str, parent: &str) -> Result<Option<String>, String> {
        let saved = self
            .conn
            .prepare_cached("SELECT value FROM meta WHERE key='task_project:'||?1")
            .and_then(|mut query| query.query_row([group], |row| row.get(0)).optional())
            .map_err(failed)?;
        match saved {
            Some(project) => Ok(Some(project)),
            None => self.delegation_project(parent),
        }
    }

    pub(crate) fn project_capacity(&self, project: &str, limit: u8) -> Result<ProjectCapacity, String> {
        let ready = ready_for_place();
        let mut query = self
            .conn
            .prepare_cached(&format!(
                "SELECT g.parent_thread, b.value,
                count(*) FILTER (WHERE {ATTACHED} AND NOT {YIELDED}),
                count(*) FILTER (WHERE {ready})
             {PROJECT_TASKS}
             GROUP BY g.parent_thread,b.value"
            ))
            .map_err(failed)?;
        let mut budget = ProjectCapacity {
            limit,
            active: 0,
            queued: 0,
        };
        let mut rows = query.query([project]).map_err(failed)?;
        while let Some(row) = rows.next().map_err(failed)? {
            let bound: Option<String> = row.get(1).map_err(failed)?;
            if bound.is_none() {
                let parent: String = row.get(0).map_err(failed)?;
                if self.delegation_project(&parent)?.as_deref() != Some(project) {
                    continue;
                }
            }
            budget.active += row.get::<_, u32>(2).map_err(failed)? as usize;
            budget.queued += row.get::<_, u32>(3).map_err(failed)? as usize;
        }
        Ok(budget)
    }

    pub(super) fn reserve_project_places(&self, parent: &str, group: &str, limit: u8) -> Result<Option<usize>, String> {
        let Some(project) = self.delegation_project(parent)? else {
            return Ok(None);
        };
        let capacity = self.project_capacity(&project, limit)?;
        self.bind_group_project(group, &project)?;
        Ok(Some(capacity.available()))
    }

    pub(super) fn bind_group_project(&self, group: &str, project: &str) -> Result<(), String> {
        self.conn
            .execute(
                "INSERT OR IGNORE INTO meta (key,value) VALUES ('task_project:'||?1,?2)",
                params![group, project],
            )
            .map(drop)
            .map_err(failed)
    }

    pub(crate) fn answering_task(&self, child: &str) -> Result<Option<(String, String)>, String> {
        let result: Option<(String, String)> = self
            .conn
            .prepare_cached("SELECT id,group_id FROM tasks WHERE child_thread=?1 AND ended_at IS NULL")
            .and_then(|mut query| {
                query
                    .query_row([child], |row| Ok((row.get(0)?, row.get(1)?)))
                    .optional()
            })
            .map_err(failed)?;
        let Some((task, group)) = result else { return Ok(None) };
        Ok(self.group_project(&group, child)?.map(|project| (task, project)))
    }

    pub(crate) fn set_project_checks(&self, checks: &BTreeMap<String, Option<&str>>) -> Result<(), String> {
        let mut current: BTreeMap<String, Option<String>> = self
            .conn
            .prepare_cached("SELECT task,waiting_for FROM project_start_checks")
            .and_then(|mut query| query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
            .map_err(failed)?;
        let changed: Vec<_> = checks
            .iter()
            .filter(|(task, reason)| current.remove(task.as_str()).as_ref().map(Option::as_deref) != Some(**reason))
            .collect();
        if changed.is_empty() && current.is_empty() {
            return Ok(());
        }
        self.all_or_none("note the assignment start checks", || {
            for (task, reason) in changed {
                self.conn
                    .execute(
                        "INSERT OR REPLACE INTO project_start_checks SELECT task,?2 FROM waiting_tasks WHERE task=?1",
                        params![task, reason],
                    )
                    .map_err(failed)?;
                self.conn
                    .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                    .map_err(failed)?;
            }
            for task in current.keys() {
                self.conn
                    .execute("DELETE FROM project_start_checks WHERE task=?1", [task])
                    .map_err(failed)?;
                self.conn
                    .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                    .map_err(failed)?;
            }
            Ok(())
        })
    }

    pub(crate) fn set_answer_waits(&self, waits: &BTreeMap<String, u8>) -> Result<(), String> {
        let current: BTreeMap<String, u8> = self
            .conn
            .prepare_cached("SELECT task,project_limit FROM answer_waits")
            .and_then(|mut query| query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
            .map_err(failed)?;
        if current == *waits {
            return Ok(());
        }
        self.all_or_none("note which answers need a project place", || {
            self.conn.execute("DELETE FROM answer_waits", []).map_err(failed)?;
            for (task, limit) in waits {
                self.conn
                    .execute("INSERT INTO answer_waits VALUES (?1,?2)", params![task, limit])
                    .map_err(failed)?;
            }
            for task in current.keys().chain(waits.keys()) {
                if current.get(task) != waits.get(task) {
                    self.conn
                        .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                        .map_err(failed)?;
                }
            }
            Ok(())
        })
    }

    pub(crate) fn queue_project_wait(&self, task: &str, project: &str, limit: u8) -> Result<(), String> {
        self.all_or_none("queue a task in its project", || {
            self.conn
                .execute(
                    "INSERT OR IGNORE INTO meta (key,value) SELECT 'task_project:'||group_id,?2 FROM tasks
                     WHERE id=?1 AND state='starting' AND ended_at IS NULL",
                    params![task, project],
                )
                .map_err(failed)?;
            self.note_project_wait(task, limit)
        })
    }

    pub(super) fn note_project_wait(&self, task: &str, limit: u8) -> Result<(), String> {
        let changed = self
            .conn
            .execute(
                "INSERT INTO meta (key,value) SELECT 'task_queue:'||id,?2 FROM tasks
                 WHERE id=?1 AND state='starting' AND ended_at IS NULL
                 ON CONFLICT(key) DO UPDATE SET value=excluded.value WHERE value<>excluded.value",
                params![task, limit.to_string()],
            )
            .map_err(failed)?;
        if changed > 0 {
            self.conn
                .execute("INSERT OR IGNORE INTO changed_waits VALUES (?1)", [task])
                .map_err(failed)?;
        }
        Ok(())
    }
}
