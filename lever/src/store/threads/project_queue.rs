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
                "SELECT CASE WHEN project_choices IS NULL AND project_state IN ('chosen','matched')
                             THEN project_id END FROM threads WHERE id=?1",
            )
            .and_then(|mut q| q.query_row([origin], |row| row.get(0)))
            .map_err(failed)
    }

    pub(crate) fn project_capacity(&self, project: &str, limit: u8) -> Result<ProjectCapacity, String> {
        self.conn
            .prepare_cached(
                "SELECT count(*) FILTER (WHERE t.child_thread IS NOT NULL
                     AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.child_thread)
                     AND NOT EXISTS (SELECT 1 FROM tasks_waiting_for_delegates WHERE task=t.id)),
                    count(*) FILTER (WHERE t.state='starting' AND b.value IS NOT NULL
                     AND NOT EXISTS (SELECT 1 FROM task_prerequisites d JOIN tasks p ON p.id=d.prerequisite
                                     WHERE d.task=t.id AND p.state<>'done'))
                 FROM tasks t CROSS JOIN task_groups g ON g.id=t.group_id
                 JOIN threads parent ON parent.id=g.parent_thread
                 LEFT JOIN meta b ON b.key='task_project:'||g.id
                 WHERE t.ended_at IS NULL AND coalesce(b.value,parent.project_id)=?1",
            )
            .and_then(|mut q| {
                q.query_row([project], |row| {
                    Ok(ProjectCapacity {
                        limit,
                        active: row.get::<_, u32>(0)? as usize,
                        queued: row.get::<_, u32>(1)? as usize,
                    })
                })
            })
            .map_err(failed)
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

    pub(crate) fn note_project_wait(&self, task: &str, limit: u8) -> Result<(), String> {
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
