use super::{Folder, Membership, ProjectError, Store, candidates};
use crate::project::{CheckedMove, CopyReturn, FolderFingerprint, RecoveredFolder, SavedFingerprint, SavedFolder};
use crate::store::threads::returns::HOLD_RETURNS;
use crate::store::{RecoveredThread, WaitRecord};
use crowbar_protocol::lever::{FolderRecovery, MoveToProject, ProjectSummary, RecoverProjectFolder, ThreadLocation};
use rusqlite::{OptionalExtension, params};
use std::collections::BTreeSet;
use std::path::Path;

fn current(projects: &[ProjectSummary], location: &ThreadLocation) -> bool {
    match (&location.project, &location.folder_identity) {
        (None, None) => true,
        (Some(project), Some(identity)) => projects.iter().find(|p| p.id == *project).is_some_and(|p| {
            p.folder_identity(&location.cwd)
                .is_some_and(|saved| saved.same_folder(identity))
        }),
        _ => false,
    }
}

impl Store {
    pub(crate) fn child_thread(&self, thread: &str) -> Result<bool, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE child_thread=?1)
             OR EXISTS(SELECT 1 FROM promotions WHERE child_thread=?1)
             OR EXISTS(SELECT 1 FROM thread_sides WHERE child=?1)",
            [thread],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn copy_for_move(&self, request: &MoveToProject) -> Result<Option<Box<CopyReturn>>, ProjectError> {
        if request.to.project.is_none() || !Path::new(&request.to.cwd).starts_with(self.copies_directory()?) {
            return Ok(None);
        }
        let unavailable = || ProjectError::Filesystem("The original copy changed or is already in use.".into());
        let (receipt, saved) = self
            .conn
            .query_row(
                "SELECT receipt,folder_identity,folder_fingerprint FROM thread_launches WHERE thread=?1
                 UNION ALL SELECT NULL,folder_identity,folder_fingerprint FROM thread_forks
                 WHERE thread_id=?1 AND folder_fingerprint IS NOT NULL",
                [&request.thread],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        SavedFolder {
                            identity: row.get(1)?,
                            fingerprint: row.get(2)?,
                        },
                    ))
                },
            )
            .optional()?
            .ok_or_else(unavailable)?;
        let project = request.to.project.as_deref().ok_or_else(unavailable)?;
        let copy = if let Some(receipt) = receipt {
            let launch: crowbar_protocol::lever::ThreadLaunch = serde_json::from_str(&receipt)
                .map_err(|_| ProjectError::Storage("Could not read the original launch.".into()))?;
            let location = launch.copy.ok_or_else(unavailable)?;
            if launch.thread_id != request.thread
                || launch.project_id.as_deref() != Some(project)
                || launch.cwd != request.to.cwd
            {
                return Err(unavailable());
            }
            self.managed_copy(project, &location.copy_id)?
        } else {
            let id = Path::new(&request.to.cwd)
                .file_name()
                .and_then(|name| name.to_str())
                .ok_or_else(unavailable)?;
            self.managed_copy(project, id)?
        };
        if !copy.working.is(&request.to.cwd, &saved.identity) {
            return Err(unavailable());
        }
        let other_folders = self.other_working_folders(&copy, None)?.ok_or_else(unavailable)?;
        Ok(Some(Box::new(CopyReturn {
            copy,
            saved,
            other_folders,
        })))
    }

    fn returns_to_origin(&self, thread: &str, cwd: &str, folders: &[Folder]) -> Result<bool, ProjectError> {
        let origin = self.conn.query_row(
            "SELECT moved_from_folder FROM threads WHERE id=?1 AND moved_from_cwd=?2",
            params![thread, cwd],
            |row| row.get::<_, Option<SavedFingerprint>>(0),
        );
        Ok(match origin.optional()?.flatten() {
            Some(saved) => saved.matches(&FolderFingerprint::checked(folders)),
            None => true,
        })
    }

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
        checked: &CheckedMove,
        returning: Option<&CopyReturn>,
        old_session: Option<&str>,
        now: i64,
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        let folders = checked.folders.as_slice();
        let tx = self.conn.unchecked_transaction()?;
        let thread = &request.thread;
        let previous = Membership::read(&tx, thread)?;
        let projects = super::projects(&tx, None)?;
        let turns: i64 = tx.query_row("SELECT COUNT(*) FROM turns WHERE thread_id=?1", [thread], |r| r.get(0))?;
        if previous.cwd != request.from.cwd
            || previous.owner != request.from.project
            || previous.choices.is_some()
            || u64::try_from(turns) != Ok(request.turns)
            || !current(&projects, &request.from)
            || !current(&projects, &request.to)
            || !tx.query_row(
                "SELECT ?1 IS NULL OR EXISTS(SELECT 1 FROM projects WHERE id=?1 AND visibility='visible')",
                [&request.to.project],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(ProjectError::Invalid(
                "The thread or project changed. Review the destination again.".into(),
            ));
        }
        self.check_direct_folder(folders)?;
        if request.to.project.is_none() && !self.returns_to_origin(thread, &request.to.cwd, folders)? {
            return Err(ProjectError::Filesystem(
                "The previous folder changed or was replaced. Restore the original folder, or move the thread to another folder or project.".into(),
            ));
        }
        let copy_id = if let Some(checked) = returning {
            let current = self.copy_for_move(request)?;
            if current.is_none_or(|current| {
                checked.copy != current.copy
                    || checked.saved != current.saved
                    || !current.other_folders.is_subset(&checked.other_folders)
            }) {
                return Err(ProjectError::Filesystem(
                    "The original copy changed. Check it again.".into(),
                ));
            }
            Some(&checked.copy.id)
        } else {
            if let Some(id) = &request.to.project
                && !candidates(&tx, folders)?.contains(id)
            {
                return Err(ProjectError::Filesystem(
                    "The destination is outside this project. Choose its folder again.".into(),
                ));
            }
            None
        };
        let held = self.reset_project_session(thread, &request.to.cwd, turns != 0, old_session, now)?;
        tx.execute(
            "UPDATE threads SET project_id=?2,project_state='chosen',project_choices=NULL,copy_id=?3,
             moved_from_cwd=?4,moved_from_folder=?5 WHERE id=?1",
            params![
                thread,
                request.to.project,
                copy_id,
                checked.origin.map(|_| &request.from.cwd),
                checked.origin.map(FolderFingerprint::saved)
            ],
        )?;
        tx.execute(
            "DELETE FROM thread_launches WHERE thread=?1 AND json_extract(receipt,'$.copy_id') IS NULL",
            [thread],
        )?;
        tx.commit()?;
        Ok(held)
    }
}

const RECOVERY_THREADS: &str = "SELECT id,cwd,project_id FROM threads WHERE project_id IN
    (SELECT project FROM project_folders WHERE path=?1 AND same_folder(identity,?2))
    AND copy_id IS NULL
    AND NOT EXISTS (SELECT 1 FROM tasks WHERE child_thread=threads.id)
    AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=threads.id)
    AND NOT EXISTS (SELECT 1 FROM thread_sides WHERE child=threads.id)";

impl Store {
    pub(crate) fn recovery_paths(&self, request: &RecoverProjectFolder) -> Result<BTreeSet<String>, ProjectError> {
        if matches!(request.action, FolderRecovery::TryAgain) {
            return Ok(BTreeSet::new());
        }
        let mut query = self.conn.prepare_cached(RECOVERY_THREADS)?;
        let paths = query.query_map(params![request.path, request.identity.0], |row| row.get::<_, String>(1))?;
        Ok(paths.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn recovery_threads(
        &self,
        request: &RecoverProjectFolder,
        recovered: &RecoveredFolder,
    ) -> Result<Vec<RecoveredThread>, ProjectError> {
        let folder = &recovered.folder;
        if folder.matches_saved(request) {
            return Ok(Vec::new());
        }
        let projects = super::projects(&self.conn, None)?;
        let mut query = self.conn.prepare_cached(RECOVERY_THREADS)?;
        let mut rows = query.query(params![request.path, request.identity.0])?;
        let mut threads = Vec::new();
        let old = Path::new(&request.path);
        while let Some(row) = rows.next()? {
            let cwd = row.get::<_, String>(1)?;
            let working = recovered
                .working
                .get(&cwd)
                .ok_or_else(|| ProjectError::Invalid("A working folder changed. Check the project again.".into()))?;
            let base = if working.starts_with(old) {
                old
            } else {
                Path::new(&folder.path)
            };
            let Ok(subfolder) = working.strip_prefix(base) else {
                continue;
            };
            let project = row.get::<_, String>(2)?;
            if projects.iter().filter(|p| p.id == project).any(|p| {
                std::iter::once(&p.primary).chain(&p.folders).any(|other| {
                    let path = Path::new(other);
                    path != old && path.starts_with(base) && working.starts_with(path)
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
        recovered: &RecoveredFolder,
        threads: &[RecoveredThread],
        now: i64,
    ) -> Result<Vec<WaitRecord>, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let folder = &recovered.folder;
        super::require_unarchived(&tx, &request.project)?;
        let owners = tx
            .prepare("SELECT project FROM project_folders WHERE path=?1 AND same_folder(identity,?2) ORDER BY project")?
            .query_map(params![request.path, request.identity.0], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        if !owners.contains(&request.project) {
            return Err(ProjectError::Invalid(
                "The saved folder changed. Open the project again.".into(),
            ));
        }
        let mut held = Vec::new();
        if !folder.matches_saved(request) {
            for id in &owners {
                super::require_unarchived(&tx, id)?;
            }
            self.check_direct_folder(std::iter::once(folder).chain(&recovered.enclosing))?;
            let mut reviewed = request.shared.clone();
            reviewed.push(request.project.clone());
            reviewed.sort();
            if owners != reviewed {
                return Err(ProjectError::Invalid(
                    "Check all projects that share this folder before changing it.".into(),
                ));
            }
            if tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_folders WHERE (path=?3 OR same_folder(identity,?4))
                 AND NOT (path=?1 AND same_folder(identity,?2)))",
                params![request.path, request.identity.0, folder.path, folder.identity],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(ProjectError::Invalid(
                    "Another project folder already uses this location. Choose a different folder.".into(),
                ));
            }
            tx.execute(
                "UPDATE project_folders SET path=?3,identity=?4 WHERE path=?1 AND same_folder(identity,?2)",
                params![request.path, request.identity.0, folder.path, folder.identity],
            )?;
            for id in &owners {
                super::actions::relocate(&tx, id, &request.path, &folder.path)?;
            }
            for thread in threads {
                held.extend(self.reset_project_session(
                    &thread.id,
                    &thread.cwd,
                    thread.turn.is_some(),
                    thread.session.as_deref(),
                    now,
                )?);
                tx.execute("UPDATE threads SET project_state='chosen' WHERE id=?1", [&thread.id])?;
                tx.execute(
                    &format!("UPDATE task_groups SET {HOLD_RETURNS} AND parent_thread=?1"),
                    [&thread.id],
                )?;
                tx.execute(
                    "DELETE FROM thread_launches WHERE thread=?1 AND same_folder(folder_identity,?2)",
                    params![thread.id, request.identity.0],
                )?;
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
        for found in [
            "UPDATE project_folders SET missing=0",
            "UPDATE OR IGNORE project_folders SET identity=?2",
        ] {
            tx.execute(
                &format!("{found} WHERE path=?1 AND same_folder(identity,?2)"),
                params![folder.path, folder.identity],
            )?;
        }
        tx.execute(
            "UPDATE projects SET visibility='visible' WHERE (visibility='missing' OR id=?3)
             AND id IN (SELECT project FROM project_folders WHERE path=?1 AND same_folder(identity,?2))",
            params![folder.path, folder.identity, request.project],
        )?;
        tx.commit()?;
        Ok(held)
    }
}
