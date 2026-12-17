use super::{Folder, Membership, ProjectError, Store, candidates};
use crate::store::{RecoveredThread, WaitRecord};
use crowbar_protocol::lever::{MoveToProject, RecoverProjectFolder, ThreadLocation};
use rusqlite::{Connection, params};
use std::path::Path;

fn current(conn: &Connection, location: &ThreadLocation) -> Result<bool, ProjectError> {
    match (&location.project, &location.primary_identity) {
        (None, None) => Ok(true),
        (Some(project), Some(identity)) => Ok(conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_folders WHERE project=?1 AND main AND identity=?2)",
            params![project, identity.0],
            |row| row.get(0),
        )?),
        _ => Ok(false),
    }
}

impl Store {
    fn reset_project_session(
        &self,
        thread: &str,
        cwd: &str,
        handoff: bool,
        old_session: Option<&str>,
        now: i64,
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        if self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM root_asks WHERE thread_id=?1)",
            [thread],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(ProjectError::Invalid(
                "Finish the pending request to act as root before moving this thread.".into(),
            ));
        }
        self.change_project_session(thread, cwd, handoff, old_session, now)
            .map_err(ProjectError::Storage)?;
        let mut held = Vec::new();
        for wait in self.waits(Some(thread)).map_err(ProjectError::Storage)? {
            if wait.held.is_none()
                && let Some(record) = self.hold_wait(&wait.id, "moved", now).map_err(ProjectError::Storage)?
            {
                held.push(record);
            }
        }
        Ok(held)
    }

    pub(crate) fn move_to_project(
        &self,
        request: &MoveToProject,
        folders: &[Folder],
        old_session: Option<&str>,
        now: i64,
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let thread = &request.thread;
        let previous = Membership::read(&tx, thread)?;
        let turns: i64 = tx.query_row("SELECT COUNT(*) FROM turns WHERE thread_id=?1", [thread], |r| r.get(0))?;
        if previous.cwd != request.from.cwd
            || previous.owner != request.from.project
            || previous.choices.is_some()
            || u64::try_from(turns) != Ok(request.turns)
            || !current(&tx, &request.from)?
            || !current(&tx, &request.to)?
        {
            return Err(ProjectError::Invalid(
                "The thread or project changed. Review the destination again.".into(),
            ));
        }
        if let Some(id) = &request.to.project
            && !candidates(&tx, folders)?.contains(id)
        {
            return Err(ProjectError::Filesystem(
                "The destination is outside this project. Choose its folder again.".into(),
            ));
        }
        let held = self.reset_project_session(thread, &request.to.cwd, turns != 0, old_session, now)?;
        tx.execute(
            "UPDATE threads SET project_id=?2,project_state='chosen',project_choices=NULL WHERE id=?1",
            params![thread, request.to.project],
        )?;
        tx.commit()?;
        Ok(held)
    }
}

impl Store {
    pub(crate) fn recovery_threads(
        &self,
        request: &RecoverProjectFolder,
        folder: &Folder,
    ) -> Result<Vec<RecoveredThread>, ProjectError> {
        if request.path == folder.path && request.identity.0 == folder.identity {
            return Ok(Vec::new());
        }
        let projects = self.projects()?;
        let mut query = self.conn.prepare(
            "SELECT id,cwd,project_id FROM threads WHERE project_id IN
                (SELECT project FROM project_folders WHERE path=?1 AND identity=?2)
             AND NOT EXISTS (SELECT 1 FROM tasks WHERE child_thread=threads.id)
             AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=threads.id)",
        )?;
        let mut rows = query.query(params![request.path, request.identity.0])?;
        let mut threads = Vec::new();
        let old = Path::new(&request.path);
        while let Some(row) = rows.next()? {
            let cwd = row.get::<_, String>(1)?;
            let Ok(subfolder) = Path::new(&cwd).strip_prefix(old) else {
                continue;
            };
            let project = row.get::<_, String>(2)?;
            if projects.iter().filter(|p| p.id == project).any(|p| {
                std::iter::once(&p.primary).chain(&p.folders).any(|other| {
                    let path = Path::new(other);
                    path != old && path.starts_with(old) && Path::new(&cwd).starts_with(path)
                })
            }) {
                continue;
            }
            let cwd = if subfolder.as_os_str().is_empty() {
                folder.path.clone()
            } else {
                Path::new(&folder.path).join(subfolder).to_string_lossy().into_owned()
            };
            threads.push(RecoveredThread {
                id: row.get(0)?,
                cwd,
                session: None,
                turn: None,
            });
        }
        Ok(threads)
    }

    pub(crate) fn recover_project_folder(
        &self,
        request: &RecoverProjectFolder,
        folder: &Folder,
        threads: &[RecoveredThread],
        now: i64,
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let owners = tx
            .prepare("SELECT project FROM project_folders WHERE path=?1 AND identity=?2 ORDER BY project")?
            .query_map(params![request.path, request.identity.0], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !owners.contains(&request.project) {
            return Err(ProjectError::Invalid(
                "The saved folder changed. Open the project again.".into(),
            ));
        }
        let mut held = Vec::new();
        if request.path != folder.path || request.identity.0 != folder.identity {
            let mut reviewed = request.shared.clone();
            reviewed.push(request.project.clone());
            reviewed.sort();
            if owners != reviewed {
                return Err(ProjectError::Invalid(
                    "Check all projects that share this folder before changing it.".into(),
                ));
            }
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_folders WHERE (path=?3 OR identity=?4)
                 AND NOT (path=?1 AND identity=?2))",
                params![request.path, request.identity.0, folder.path, folder.identity],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(ProjectError::Invalid(
                    "Another project folder already uses this location. Choose a different folder.".into(),
                ));
            }
            tx.execute(
                "UPDATE project_folders SET path=?3,identity=?4 WHERE path=?1 AND identity=?2",
                params![request.path, request.identity.0, folder.path, folder.identity],
            )?;
            for thread in threads {
                held.extend(self.reset_project_session(
                    &thread.id,
                    &thread.cwd,
                    thread.turn.is_some(),
                    thread.session.as_deref(),
                    now,
                )?);
                tx.execute("UPDATE threads SET project_state='chosen' WHERE id=?1", [&thread.id])?;
            }
            tx.execute(
                "UPDATE threads SET project_state='pending' WHERE project_state='matched'",
                [],
            )?;
        }
        tx.execute(
            "UPDATE threads SET project_state='pending' WHERE project_state='unavailable'",
            [],
        )?;
        tx.commit()?;
        Ok(held)
    }
}
