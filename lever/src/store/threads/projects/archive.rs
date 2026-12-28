use super::{ProjectError, Store, params, sys};
use crate::store::{ArchiveScope, ArchiveThread, ProjectStop};

fn changed() -> ProjectError {
    ProjectError::Invalid("This project changed. Review it again before archiving.".into())
}

impl Store {
    pub(crate) fn in_archived_project(&self, thread: &str) -> Result<bool, String> {
        self.conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM threads t JOIN projects p ON p.id=t.project_id
             WHERE t.id=?1 AND p.archive_id IS NOT NULL)",
                [thread],
                |row| row.get(0),
            )
            .map_err(|e| format!("Could not check the thread’s project. {e}"))
    }

    fn archive_ids(&self, sql: &str, thread: &str) -> Result<Vec<String>, ProjectError> {
        let mut query = self.conn.prepare_cached(sql)?;
        Ok(query
            .query_map([thread], |row| row.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn archive_scope(&self, project: &str) -> Result<ArchiveScope, ProjectError> {
        let project = self
            .projects()?
            .into_iter()
            .find(|row| row.id == project)
            .ok_or_else(changed)?;
        let epoch = self
            .conn
            .query_row("SELECT archive_epoch FROM projects WHERE id=?1", [&project.id], |row| {
                row.get(0)
            })?;
        let mut query = self.conn.prepare_cached(&format!(
            "WITH RECURSIVE roots(id,turn) AS (SELECT id,NULL FROM threads WHERE project_id=?1 AND archived=0),
             {}, affected(id) AS (SELECT id FROM roots UNION SELECT child FROM branch JOIN threads ON child=id WHERE archived=0)
             SELECT affected.id, affected.id IN (SELECT id FROM roots),
                    (SELECT COUNT(*) FROM turns WHERE thread_id=affected.id),
                    EXISTS(SELECT 1 FROM turns WHERE thread_id=affected.id AND state='working'),
                    threads.title
             FROM affected JOIN threads ON threads.id=affected.id ORDER BY affected.id", super::super::ATTACHED_BRANCH
        ))?;
        let mut rows = query.query([&project.id])?;
        let mut threads = Vec::new();
        while let Some(row) = rows.next()? {
            let id: String = row.get(0)?;
            if self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM queued WHERE thread_id=?1 AND state IN ('steering','confirming'))",
                [&id],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(ProjectError::Invalid(
                    "A message is still being sent. Review the project again when it settles.".into(),
                ));
            }
            let queued = self.archive_ids(
                "SELECT id FROM queued WHERE thread_id=?1 AND state='queued' ORDER BY seq",
                &id,
            )?;
            let asks = self.archive_ids("SELECT id FROM root_asks WHERE thread_id=?1 ORDER BY id", &id)?;
            let reports = self.archive_ids(
                "SELECT id FROM task_groups WHERE parent_thread=?1 AND delivery IN ('collecting','ready','held') ORDER BY id",
                &id,
            )?;
            let waits = self
                .waits(Some(&id))
                .map_err(ProjectError::Storage)?
                .into_iter()
                .filter(|wait| wait.held.is_none())
                .collect();
            let pending_asks = if asks.is_empty() {
                0
            } else {
                self.pending_root_ask_turns(&id)?.len()
            };
            threads.push(ArchiveThread {
                id,
                title: row.get(4)?,
                member: row.get(1)?,
                turns: row.get::<_, i64>(2)? as u64,
                working: row.get(3)?,
                queued,
                asks,
                pending_asks,
                reports,
                waits,
            });
        }
        Ok(ArchiveScope {
            project,
            epoch,
            threads,
        })
    }

    pub(crate) fn archive_project(&self, scope: &ArchiveScope, now: i64) -> Result<ProjectStop, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        if self.archive_scope(&scope.project.id)? != *scope {
            return Err(changed());
        }
        let mut stop = ProjectStop {
            archive: sys::random_hex(16),
            promoted: Vec::new(),
            held: Vec::new(),
            dropped: Vec::new(),
        };
        for thread in &scope.threads {
            if thread.member {
                stop.promoted.extend(
                    self.mark_tasks_stopped(Some(&thread.id), None, None)
                        .map_err(ProjectError::Storage)?,
                );
            }
            tx.execute("UPDATE threads SET waits_stopped=1 WHERE id=?1", [&thread.id])?;
            if tx.execute("DELETE FROM root_asks WHERE thread_id=?1", [&thread.id])? != thread.asks.len() {
                return Err(changed());
            }
            for wait in &thread.waits {
                stop.held.push(
                    self.hold_wait(&wait.id, "stop", now)
                        .map_err(ProjectError::Storage)?
                        .ok_or_else(changed)?,
                );
            }
            if !thread.queued.is_empty() {
                stop.dropped.push((
                    thread.id.clone(),
                    self.drop_queued(&thread.id, None).map_err(ProjectError::Storage)?,
                ));
            }
        }
        tx.execute(
            "UPDATE threads SET archived=1,project_archive=?2 WHERE project_id=?1 AND archived=0",
            params![scope.project.id, stop.archive],
        )?;
        tx.execute(
            "UPDATE projects SET visibility='removed',archive_id=?2,archive_epoch=archive_epoch+1 WHERE id=?1",
            params![scope.project.id, stop.archive],
        )?;
        tx.commit()?;
        Ok(stop)
    }

    pub(crate) fn restore_project(&self, project: &str, archive: &str) -> Result<Vec<String>, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        if tx.execute(
            "UPDATE projects SET visibility='visible',archive_id=NULL WHERE id=?1 AND archive_id=?2",
            params![project, archive],
        )? != 1
        {
            return Err(ProjectError::Invalid(
                "This archive changed. Check Archived again.".into(),
            ));
        }
        let restored = tx.prepare(
            "UPDATE threads SET archived=0,project_archive=NULL WHERE project_id=?1 AND project_archive=?2 RETURNING id",
        )?.query_map(params![project, archive], |row| row.get(0))?.collect::<rusqlite::Result<_>>()?;
        tx.commit()?;
        Ok(restored)
    }
}
