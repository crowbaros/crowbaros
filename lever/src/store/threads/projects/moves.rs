use super::{Folder, Membership, ProjectError, Store, candidates};
use crate::store::WaitRecord;
use crowbar_protocol::lever::{MoveToProject, ThreadLocation};
use rusqlite::{Connection, params};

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
