use super::Store;
use crowbar_protocol::lever::ProjectCapacity;
use rusqlite::params;

fn failed(error: rusqlite::Error) -> String {
    format!("could not check the project's assignment queue: {error}")
}

impl Store {
    pub(crate) fn delegation_project(&self, thread: &str) -> Result<Option<String>, String> {
        let origin = self.lineage(thread)?.origin;
        self.conn
            .prepare_cached(
                "SELECT CASE WHEN t.project_choices IS NULL AND t.project_state IN ('chosen','matched','pending')
                             AND p.archive_id IS NULL AND p.visibility='visible' THEN t.project_id END
                 FROM threads t LEFT JOIN projects p ON p.id=t.project_id WHERE t.id=?1",
            )
            .and_then(|mut q| q.query_row([origin], |row| row.get(0)))
            .map_err(failed)
    }

    pub(crate) fn project_capacity(&self, project: &str, limit: u8) -> Result<ProjectCapacity, String> {
        let mut query = self
            .conn
            .prepare_cached(
                "SELECT g.parent_thread, b.value,
                count(*) FILTER (WHERE t.child_thread IS NOT NULL
                  AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                  AND NOT EXISTS (SELECT 1 FROM tasks_waiting_for_delegates WHERE task=t.id)),
                count(*) FILTER (WHERE t.state='starting' AND t.id IN (SELECT task FROM waiting_tasks)
                  AND NOT EXISTS (SELECT 1 FROM task_prerequisites d JOIN tasks p ON p.id=d.prerequisite
                                  WHERE d.task=t.id AND p.state<>'done'))
             FROM tasks t CROSS JOIN task_groups g ON g.id=t.group_id
             LEFT JOIN meta b ON b.key='task_project:'||g.id
             WHERE t.ended_at IS NULL AND (b.value=?1 OR b.value IS NULL)
             GROUP BY g.parent_thread,b.value",
            )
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
        self.conn
            .execute(
                "INSERT INTO meta (key,value) VALUES ('task_project:'||?1,?2)",
                params![group, project],
            )
            .map_err(failed)?;
        Ok(Some(capacity.available()))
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
