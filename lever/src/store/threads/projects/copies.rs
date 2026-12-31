mod integration;
mod removal;

use super::Store;
use crate::cgroup::{CopyRelease, SavedGroup};
use crate::project::actions::CopySetup;
use crate::project::copies::removal::REMOVING;
use crate::project::copies::{BRANCH_TAKEN, CopyPage, CopyPlan, CopyUse};
use crate::project::{Folder, FolderFingerprint, ForkChoice, ProjectError};
use crate::store::SharedCopy;
use crowbar_protocol::lever::{
    ChooseForkCopy, CopyFolder, CopyUser, CreateProjectCopy, ProjectCopies, ProjectCopy, ThreadCopy, ThreadLaunch,
};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const PAGE_SIZE: usize = 16;
const RECOVERING: &str = r#"{"recovering":1}"#;
const INTERRUPTED_VACANCY: &str = r#"{"recovering":2}"#;
const UNVERIFIED_GROUP: &str = r#"{"recovering":1,"absent":true,"vacant":false}"#;
const MARK_GROUPS: &str = "UPDATE meta SET value=json_insert(value,'$.recovering',1)
    WHERE key GLOB 'process_group:*'";
const REPLACE_GROUP_MARKS: &str = "INSERT OR REPLACE INTO meta(key,value)
    SELECT key,json_insert(value,'$.recovering',1) FROM meta WHERE key GLOB 'process_group:*'";
const MARK_GROUP: &str = "UPDATE meta SET value=json_patch(value,?2) WHERE key=?1";
const REPLACE_GROUP_MARK: &str = "INSERT OR REPLACE INTO meta(key,value)
    SELECT key,json_patch(value,?2) FROM meta WHERE key=?1";
const USES_COPY: &str = "copy_id=?1 OR cwd=?2 OR (cwd>=?2||'/' AND cwd<?2||'0')
    OR id IN (SELECT w.thread FROM shared_copy_folders w JOIN threads t ON t.id=w.thread AND t.cwd=w.cwd
              WHERE w.copy_id=?1)";
const COPY_IN_USE: &str = "Another thread already uses this copy. Choose a different copy.";
pub(super) const COPY_FOR_TASK: &str = "This copy is being prepared for a delegate. Choose a different copy.";

fn recovery_mark(group: &SavedGroup) -> Option<&'static str> {
    if group.vacancy_observed() {
        Some(INTERRUPTED_VACANCY)
    } else if group.unverified() {
        Some(UNVERIFIED_GROUP)
    } else {
        None
    }
}

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn copy_mismatch() -> ProjectError {
    invalid("The thread no longer matches its copy. Check its location.")
}

fn read_copy(details: &str) -> Result<ProjectCopy, ProjectError> {
    serde_json::from_str(details).map_err(|_| ProjectError::Storage("Could not read the saved copy.".into()))
}

fn encode(value: &impl serde::Serialize) -> Result<String, ProjectError> {
    serde_json::to_string(value).map_err(|_| ProjectError::Storage("Could not record the copy choices.".into()))
}

struct DelegateCopy {
    parent: String,
    owner: Option<String>,
    cwd: String,
    folder_id: String,
    independent: bool,
    exact_root: bool,
    copy: Box<ProjectCopy>,
}

impl Store {
    /// The threads, including those reserved for copy setup, whose project
    /// actions this Lever may have started.
    pub(crate) fn project_action_owners(&self) -> Result<HashSet<String>, String> {
        let mut stmt = self
            .conn
            .prepare(
                "SELECT id FROM threads
                 UNION SELECT json_extract(setup,'$.attempt.thread') FROM project_copies
                 WHERE json_extract(setup,'$.attempt.thread') IS NOT NULL",
            )
            .map_err(|e| format!("could not read project action owners: {e}"))?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(|e| format!("could not read project action owners: {e}"))?;
        rows.collect::<Result<HashSet<_>, _>>()
            .map_err(|e| format!("could not read a project action owner: {e}"))
    }

    fn mark_groups(&self, statement: &str) -> Result<HashMap<String, SavedGroup>, String> {
        let failed = |e| format!("could not save control group recovery: {e}");
        let guard = self.conn.unchecked_transaction().map_err(failed)?;
        let saved = self.saved_groups()?;
        let marked = guard.execute(statement, []).map_err(failed)?;
        if marked != saved.len() {
            return Err("Could not mark all control groups for recovery.".into());
        }
        guard.commit().map_err(failed)?;
        Ok(saved)
    }

    pub(crate) fn recover_groups(
        &self,
        inspect: impl FnOnce(&HashMap<String, SavedGroup>) -> Vec<(String, Option<SavedGroup>)>,
    ) -> Result<(), String> {
        let (saved, status) = match self.mark_groups(MARK_GROUPS) {
            Ok(groups) => (groups, Ok(())),
            Err(error) => {
                let groups = self.mark_groups(REPLACE_GROUP_MARKS)?;
                (groups, Err(error))
            }
        };
        let updates = inspect(&saved).into_iter().collect::<HashMap<_, _>>();
        let mut observations_saved = true;
        for (owner, update) in &updates {
            let Some(mark) = update.as_ref().and_then(recovery_mark) else {
                continue;
            };
            if mark == UNVERIFIED_GROUP && !saved.get(owner).is_some_and(SavedGroup::previously_drained) {
                continue;
            }
            observations_saved &= self.mark_group(&format!("process_group:{owner}"), mark);
        }
        if !observations_saved {
            return Err("Could not preserve a control group observation.".into());
        }
        let failed = |e| format!("could not finish control group recovery: {e}");
        let finish = self.conn.unchecked_transaction().map_err(failed)?;
        for (owner, group) in &saved {
            self.save_group(owner, updates.get(owner).map_or(Some(group), Option::as_ref))?;
        }
        finish.commit().map_err(failed)?;
        status
    }

    fn group_updated_or_absent(&self, key: &str, written: rusqlite::Result<usize>) -> bool {
        match written {
            Ok(1) => true,
            Ok(0) => self
                .conn
                .query_row("SELECT NOT EXISTS(SELECT 1 FROM meta WHERE key=?1)", [key], |row| {
                    row.get(0)
                })
                .unwrap_or(false),
            _ => false,
        }
    }

    fn mark_group(&self, key: &str, mark: &str) -> bool {
        if self.group_updated_or_absent(key, self.conn.execute(MARK_GROUP, [key, mark])) {
            return true;
        }
        let _ = self.conn.execute(REPLACE_GROUP_MARK, [key, mark]);
        false
    }

    pub(crate) fn save_vacant_group(&self, owner: &str, group: &SavedGroup) -> bool {
        let mark = recovery_mark(group).unwrap_or(RECOVERING);
        self.mark_group(&format!("process_group:{owner}"), mark) && self.save_group(owner, Some(group)).is_ok()
    }

    pub(crate) fn save_group(&self, owner: &str, group: Option<&SavedGroup>) -> Result<(), String> {
        let key = format!("process_group:{owner}");
        let written = if let Some(group) = group {
            let value = serde_json::to_string(group).map_err(|e| format!("could not record the control group: {e}"))?;
            self.conn.execute(
                "INSERT OR REPLACE INTO meta(key,value) VALUES (?1,?2)",
                params![key, value],
            )
        } else {
            self.conn.execute("DELETE FROM meta WHERE key=?1", [key])
        }
        .map_err(|e| format!("could not save the control group: {e}"))?;
        if written != 1 {
            return Err("Could not save the control group.".into());
        }
        Ok(())
    }

    pub(crate) fn release_group_copy(&self, owner: &str, copy: &str, kind: CopyRelease) -> bool {
        let sql = match kind {
            CopyRelease::Standalone => {
                "DELETE FROM meta WHERE key=?1 AND json_extract(value,'$.copy')=?2 AND json_extract(value,'$.standalone')"
            }
            CopyRelease::Thread => {
                "UPDATE meta SET value=json_remove(value,'$.copy')
                 WHERE key=?1 AND json_extract(value,'$.copy')=?2 AND NOT json_extract(value,'$.standalone')"
            }
            CopyRelease::RecoveredThread => {
                "UPDATE meta SET value=json_remove(value,'$.copy','$.recovering')
                 WHERE key=?1 AND json_extract(value,'$.copy')=?2 AND NOT json_extract(value,'$.standalone')"
            }
            CopyRelease::AbsentThread => {
                "UPDATE meta SET value=json_set(json_remove(value,'$.copy'),'$.absent',json('true'))
                 WHERE key=?1 AND json_extract(value,'$.copy')=?2 AND NOT json_extract(value,'$.standalone')"
            }
        };
        let key = format!("process_group:{owner}");
        self.group_updated_or_absent(&key, self.conn.execute(sql, params![key, copy]))
    }

    pub(crate) fn saved_groups(&self) -> Result<HashMap<String, SavedGroup>, String> {
        let failed = |e| format!("could not read control groups: {e}");
        let mut stmt = self
            .conn
            .prepare(
                "SELECT substr(key,length('process_group:')+1),value
                 FROM meta WHERE key GLOB 'process_group:*'",
            )
            .map_err(failed)?;
        let rows = stmt
            .query_map([], |row| Ok((row.get(0)?, row.get::<_, String>(1)?)))
            .map_err(failed)?;
        let mut groups = HashMap::new();
        for row in rows {
            let (owner, value) = row.map_err(failed)?;
            let group = serde_json::from_str(&value).map_err(|_| "Could not read a saved control group.")?;
            groups.insert(owner, group);
        }
        Ok(groups)
    }

    pub(crate) fn copies_directory(&self) -> Result<PathBuf, ProjectError> {
        let state = self
            .path()
            .parent()
            .ok_or_else(|| ProjectError::Storage("Missing Lever state folder.".into()))?;
        Ok(std::path::absolute(state)?.join("copies"))
    }

    pub(crate) fn fork_choice(&self, choice: &ChooseForkCopy) -> Result<Box<ForkChoice>, ProjectError> {
        let (cwd, previous) = self
            .conn
            .query_row(
                "SELECT t.cwd,t.copy_id FROM thread_forks f JOIN threads t ON t.id=f.thread_id
             WHERE f.thread_id=?1 AND t.project_id=?2 AND t.project_state='chosen' AND t.project_choices IS NULL
               AND NOT t.archived AND t.harness_session_id IS NULL AND NOT f.native
               AND NOT EXISTS(SELECT 1 FROM turns WHERE thread_id=f.thread_id
                   AND turn_number > CASE WHEN f.before=1 AND f.message='\"message\"' THEN f.boundary - 1 ELSE f.boundary END)",
                params![choice.thread, choice.project],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, Option<String>>(1)?)),
            )
            .optional()?
            .ok_or_else(|| invalid("Choose a copy for this fork before sending its first message."))?;
        let copy = self.managed_copy(&choice.project, &choice.copy)?;
        let same_source = match &previous {
            Some(id) => {
                (!choice.original || id == &copy.id)
                    && self
                        .thread_copy(&choice.thread)?
                        .is_some_and(|current| current.source == copy.source)
            }
            None => !choice.original || cwd == copy.source.path,
        };
        if !same_source {
            return Err(invalid("Choose a copy of this fork’s project folder."));
        }
        let other_folders = if choice.original || previous.as_ref() == Some(&copy.id) {
            BTreeSet::new()
        } else {
            self.free_copy(&copy)?
        };
        Ok(Box::new(ForkChoice {
            choice: choice.clone(),
            copy,
            cwd,
            previous,
            other_folders,
        }))
    }

    pub(crate) fn free_copy(&self, copy: &ProjectCopy) -> Result<BTreeSet<String>, ProjectError> {
        self.copy_available(&copy.id)?;
        if matches!(
            self.copy_setup(copy)?,
            Some(CopySetup::Review(_) | CopySetup::Attempt { .. })
        ) {
            return Err(invalid(
                "Finish reviewing or recovering setup before choosing this copy.",
            ));
        }
        self.other_working_folders(copy, None)?
            .ok_or_else(|| invalid(COPY_IN_USE))
    }

    pub(crate) fn copy_uses(&self, page: &CopyPage) -> Result<Vec<CopyUse>, ProjectError> {
        page.copies
            .iter()
            .map(|copy| {
                let path = &copy.working.path;
                let used_by = self
                    .conn
                    .query_row(
                        &format!("SELECT id,title FROM threads WHERE {USES_COPY} ORDER BY copy_id IS NULL,archived,id LIMIT 1"),
                        params![copy.id, path],
                        |row| {
                            Ok(CopyUser {
                                thread: row.get(0)?,
                                title: row.get(1)?,
                            })
                        },
                    )
                    .optional()?;
                Ok(CopyUse {
                    used_by,
                    held: self.copy_reserved(&copy.id, None)?
                        || self.copy_setup(copy)?.is_some_and(|setup| setup != CopySetup::Used),
                })
            })
            .collect()
    }

    pub(super) fn project_for_copy(
        &self,
        project: &str,
        id: &str,
        folders: &[Folder],
    ) -> Result<crate::store::ThreadProject, ProjectError> {
        super::require_unarchived(&self.conn, project)?;
        let copy = self.managed_copy(project, id)?;
        self.free_copy(&copy)?;
        if folders
            .first()
            .is_none_or(|folder| !copy.working.is(&folder.path, &folder.identity))
        {
            return Err(copy_mismatch());
        }
        Ok(crate::store::ThreadProject::Chosen(project.to_owned()))
    }

    pub(in crate::store) fn claim_copy(
        &self,
        receipt: &ThreadLaunch,
        folder: FolderFingerprint,
    ) -> Result<(), ProjectError> {
        let (Some(project), Some(bound)) = (&receipt.project_id, &receipt.copy) else {
            return Err(copy_mismatch());
        };
        let copy = self.managed_copy(project, &bound.copy_id)?;
        if ThreadCopy::from(copy.as_ref()) != **bound || copy.working.path != receipt.cwd {
            return Err(copy_mismatch());
        }
        let claimed = self.conn.execute(
            "UPDATE threads SET copy_id=?1 WHERE id=?2 AND cwd=?3 AND project_id=?4
             AND NOT EXISTS(SELECT 1 FROM threads WHERE id<>?2 AND (copy_id=?1 OR cwd=?3))",
            params![copy.id, receipt.thread_id, receipt.cwd, project],
        )?;
        if claimed != 1 {
            return Err(invalid(COPY_IN_USE));
        }
        self.check_copy_reservation(&copy.id, None)?;
        self.mark_copy_used(&copy)?;
        self.conn.execute(
            "INSERT INTO thread_launches (thread,folder_identity,folder_fingerprint,configured_access,receipt)
             VALUES (?1,?2,?3,0,?4)",
            params![receipt.thread_id, copy.working.identity, folder, encode(receipt)?],
        )?;
        Ok(())
    }

    pub(in crate::store::threads) fn claim_task_copy(
        &self,
        parent: &str,
        copy: &ProjectCopy,
        receipt: &ThreadLaunch,
        folder: FolderFingerprint,
    ) -> Result<(), ProjectError> {
        if self.copy_setup(copy)? != Some(CopySetup::Task(parent.to_owned())) {
            return Err(invalid("This copy was not made for this delegate."));
        }
        let given_in = self.copy_for_thread(parent)?;
        let from_a_copy = given_in.is_some_and(|(given_in, _)| given_in.project == copy.project);
        self.conn.execute(
            "UPDATE threads SET project_id=?2,project_state='chosen'
             WHERE id=?1 AND (project_id=?2 OR ?3 AND project_id IS NULL)",
            params![receipt.thread_id, copy.project, from_a_copy],
        )?;
        self.claim_copy(receipt, folder)
    }

    pub(crate) fn choose_fork_copy(
        &self,
        checked: &ForkChoice,
        folders: &[Folder],
        now: i64,
    ) -> Result<String, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let choice = &checked.choice;
        let current = self.fork_choice(choice)?;
        let copy = &checked.copy;
        let target = if choice.original { &copy.source } else { &copy.working };
        let selected = (!choice.original).then_some(&copy.id);
        if current.cwd != checked.cwd
            || current.previous != checked.previous
            || current.copy != *copy
            || !current.other_folders.is_subset(&checked.other_folders)
            || folders
                .first()
                .is_none_or(|folder| !target.is(&folder.path, &folder.identity))
        {
            return Err(invalid("The fork or copy changed. Check the folder again."));
        }
        if current.previous.as_ref() == selected {
            if !self.catalog_folder_matches(&choice.thread, folders)? {
                return Err(invalid("The working folder changed. Check its location."));
            }
            return Ok(target.path.clone());
        }
        self.check_direct_folder(folders)?;
        if selected.is_some() {
            self.mark_copy_used(copy)?;
        }
        tx.execute(
            "UPDATE threads SET cwd=?1,copy_id=?2,updated_at=?3 WHERE id=?4",
            params![target.path, selected, now, choice.thread],
        )?;
        tx.execute(
            "UPDATE thread_forks SET folder_identity=?1,folder_fingerprint=?2 WHERE thread_id=?3",
            params![
                selected.map(|_| &target.identity),
                selected.map(|_| FolderFingerprint::checked(folders)),
                choice.thread
            ],
        )?;
        tx.commit()?;
        Ok(target.path.clone())
    }

    pub(in crate::store::threads) fn mark_copy_used(&self, copy: &ProjectCopy) -> Result<(), ProjectError> {
        self.copy_available(&copy.id)?;
        self.conn.execute(
            "UPDATE project_copies SET setup=?1 WHERE project=?2 AND id=?3",
            params![encode(&CopySetup::Used)?, copy.project, copy.id],
        )?;
        Ok(())
    }

    fn copy_source(&self, project: &str, folder: Option<&str>) -> Result<CopyFolder, ProjectError> {
        self.conn
            .query_row(
                "SELECT path,identity FROM project_folders
             WHERE project=?1 AND ((?2 IS NULL AND main=1) OR path=?2)",
                params![project, folder],
                |row| {
                    Ok(CopyFolder {
                        path: row.get(0)?,
                        identity: row.get(1)?,
                    })
                },
            )
            .optional()?
            .ok_or_else(|| invalid("Choose a folder listed for this project."))
    }

    pub(crate) fn copy_plan(&self, request: &CreateProjectCopy) -> Result<CopyPlan, ProjectError> {
        super::require_unarchived(&self.conn, &request.project)?;
        let source = self.copy_source(&request.project, request.folder.as_deref())?;
        let saved = self
            .conn
            .query_row(
                "SELECT request,id FROM project_copies WHERE project=?1 AND request_key=?2",
                params![request.project, request.key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((choices, id)) = saved {
            let copy = self.managed_copy(&request.project, &id)?;
            if choices != encode(request)? || copy.key != request.key || copy.source != source {
                return Err(invalid(
                    "This key belongs to a different copy. Check the choices or use a new key.",
                ));
            }
            return Ok(CopyPlan::Existing(copy));
        }
        self.check_copy_branch(&source, request.branch.as_deref())?;
        let state = self
            .path()
            .parent()
            .ok_or_else(|| ProjectError::Storage("Missing Lever state folder.".into()))?;
        Ok(CopyPlan::New {
            source,
            state: state.to_owned(),
        })
    }

    fn check_copy_branch(&self, source: &CopyFolder, branch: Option<&str>) -> Result<(), ProjectError> {
        if self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM project_copies WHERE branch=?2 AND source_identity=?1)",
            params![source.identity, branch],
            |row| row.get::<_, bool>(0),
        )? {
            return Err(invalid(BRANCH_TAKEN));
        }
        Ok(())
    }

    pub(crate) fn save_copy(&self, request: &CreateProjectCopy, copy: &ProjectCopy) -> Result<(), ProjectError> {
        let source = self.copy_source(&request.project, request.folder.as_deref())?;
        if source != copy.source {
            return Err(invalid(
                "The project's folders changed. Check the source before trying again.",
            ));
        }
        let branch = copy.git.as_ref().map(|git| git.branch.as_str());
        self.check_copy_branch(&source, branch)?;
        self.conn.execute(
            "INSERT INTO project_copies(id,project,request_key,request,source_identity,branch,details)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                copy.id,
                request.project,
                request.key,
                encode(request)?,
                copy.source.identity,
                branch,
                encode(copy)?
            ],
        )?;
        Ok(())
    }

    pub(in crate::store::threads) fn update_task_copy(
        &self,
        child: &str,
        copy: &ProjectCopy,
    ) -> Result<(), ProjectError> {
        let old = self.thread_copy(child)?.ok_or_else(copy_mismatch)?;
        let git = copy.git.as_ref().ok_or_else(copy_mismatch)?;
        let previous = old.git.as_ref().ok_or_else(copy_mismatch)?;
        let comparison = if git.base_revision == previous.base_revision {
            &previous.previous_revision
        } else {
            &previous.base_revision
        };
        if old.id != copy.id
            || old.working != copy.working
            || old.source != copy.source
            || old.project != copy.project
            || old.from != copy.from
            || old.requested_exclusions != copy.requested_exclusions
            || git.branch != previous.branch
            || git.compared != previous.compared
            || git.base_revision.is_none()
            || &git.previous_revision != comparison
        {
            return Err(copy_mismatch());
        }
        let updated = self.conn.execute(
            "UPDATE project_copies SET details=?1 WHERE id=?2 AND project=?3",
            params![encode(copy)?, copy.id, copy.project],
        )?;
        if updated != 1 {
            return Err(copy_mismatch());
        }
        Ok(())
    }

    pub(crate) fn save_task_copy(
        &self,
        request: &CreateProjectCopy,
        copy: &ProjectCopy,
        parent: &str,
    ) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        self.save_copy(request, copy)?;
        let held = tx.execute(
            "UPDATE project_copies SET setup=?1 WHERE id=?2 AND EXISTS(SELECT 1 FROM threads WHERE id=?3)",
            params![encode(&CopySetup::Task(parent.to_owned()))?, copy.id, parent],
        )?;
        if held != 1 {
            return Err(ProjectError::Cancelled);
        }
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn unstarted_copies(&self) -> Result<Vec<ProjectCopy>, ProjectError> {
        let mut statement = self
            .conn
            .prepare("SELECT details FROM project_copies WHERE json_extract(setup,'$.task') IS NOT NULL")?;
        let mut rows = statement.query([])?;
        let mut copies = Vec::new();
        while let Some(row) = rows.next()? {
            copies.push(read_copy(&row.get::<_, String>(0)?)?);
        }
        Ok(copies)
    }

    pub(crate) fn copy_unstarted(&self, copy: &ProjectCopy) -> Result<bool, ProjectError> {
        let path = &copy.working.path;
        Ok(self.copies_directory()?.join(&copy.id) == Path::new(path)
            && self.conn.query_row(
                &format!("SELECT EXISTS(SELECT 1 FROM project_copies WHERE id=?1 AND json_extract(setup,'$.task') IS NOT NULL
                    AND NOT EXISTS(SELECT 1 FROM threads WHERE {USES_COPY})
                    AND NOT EXISTS(SELECT 1 FROM launch_requests WHERE preparing_copy=?1))"),
                params![copy.id, path],
                |row| row.get::<_, bool>(0),
            )?)
    }

    pub(crate) fn keep_unstarted_copy(&self, id: &str) -> Result<(), ProjectError> {
        self.with_full_sync(|| {
            self.conn.execute(
                "UPDATE project_copies SET setup=NULL WHERE id=?1 AND json_extract(setup,'$.task') IS NOT NULL",
                [id],
            )?;
            Ok(())
        })
    }

    pub(in crate::store::threads) fn saved_copy(&self, id: &str) -> Result<Option<ProjectCopy>, ProjectError> {
        let details: Option<String> = self
            .conn
            .query_row(
                "SELECT details FROM project_copies WHERE id=?1
               AND json_extract(setup,'$') IS NOT 'removed' AND json_extract(setup,'$.removing') IS NULL",
                [id],
                |row| row.get(0),
            )
            .optional()?;
        details.as_deref().map(read_copy).transpose()
    }

    pub(crate) fn managed_copy(&self, project: &str, id: &str) -> Result<Box<ProjectCopy>, ProjectError> {
        let unavailable = || invalid("Choose a managed copy listed for this project.");
        let details = self
            .conn
            .query_row(
                "SELECT details FROM project_copies WHERE project=?1 AND id=?2",
                params![project, id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
            .ok_or_else(unavailable)?;
        let copy = read_copy(&details)?;
        self.copy_available(id)?;
        if copy.id != id
            || copy.project != project
            || Path::new(id).file_name().and_then(|name| name.to_str()) != Some(id)
            || self.copies_directory()?.join(id) != Path::new(&copy.working.path)
            || self.copy_source(project, Some(&copy.source.path))? != copy.source
            || copy.source.identity == copy.working.identity
        {
            return Err(unavailable());
        }
        Ok(Box::new(copy))
    }

    fn copy_available(&self, id: &str) -> Result<(), ProjectError> {
        let status = self
            .conn
            .query_row(
                "SELECT CASE WHEN json_extract(setup,'$')='removed' THEN 1
             WHEN json_extract(setup,'$.removing') IS NOT NULL THEN 2 ELSE 0 END FROM project_copies WHERE id=?1",
                [id],
                |r| r.get::<_, u8>(0),
            )
            .optional()?;
        match status {
            Some(1) => Err(invalid(crowbar_protocol::lever::COPY_REMOVED)),
            Some(2) => Err(invalid(REMOVING)),
            _ => Ok(()),
        }
    }

    pub(in crate::store) fn share_copy_folder(
        &self,
        thread: &str,
        cwd: &str,
        copy: &str,
        folder: FolderFingerprint,
    ) -> rusqlite::Result<()> {
        self.conn
            .execute(
                "INSERT INTO shared_copy_folders(thread,cwd,copy_id,folder_fingerprint) VALUES(?1,?2,?3,?4)",
                params![thread, cwd, copy, folder],
            )
            .map(drop)
    }

    pub(super) fn move_copy_folder(&self, thread: &str, cwd: &str, folders: &[Folder]) -> Result<(), ProjectError> {
        let copy = self.copy_in_path(cwd)?;
        if !self.copy_folder_path_matches(cwd, folders, copy.is_some())? {
            return Err(copy_mismatch());
        }
        if let Some((copy, _)) = copy {
            if !folders
                .iter()
                .any(|folder| copy.working.is(&folder.path, &folder.identity))
            {
                return Err(copy_mismatch());
            }
            self.conn
                .execute("DELETE FROM shared_copy_folders WHERE thread=?1", [thread])?;
            self.share_copy_folder(thread, cwd, &copy.id, FolderFingerprint::checked(folders))?;
        }
        Ok(())
    }

    pub(in crate::store::threads) fn inherit_copy_folder(&self, thread: &str, parent: &str) -> rusqlite::Result<()> {
        self.conn
            .execute(
                "INSERT INTO shared_copy_folders(thread,cwd,copy_id,folder_fingerprint)
                 SELECT t.id,w.cwd,w.copy_id,w.folder_fingerprint FROM shared_copy_folders w
                 JOIN threads t ON t.id=?1 AND t.cwd=w.cwd WHERE w.thread=?2",
                params![thread, parent],
            )
            .map(drop)
    }

    pub(crate) fn shared_copy(&self, thread: &str) -> Result<Option<SharedCopy>, String> {
        self.conn
            .prepare_cached(
                "SELECT EXISTS(SELECT 1 FROM thread_sides WHERE child=t.id)
                    OR EXISTS(SELECT 1 FROM thread_forks WHERE thread_id=t.id),
                    EXISTS(SELECT 1 FROM tasks WHERE child_thread=t.id)
                    OR EXISTS(SELECT 1 FROM promotions WHERE child_thread=t.id)
                 FROM shared_copy_folders s JOIN threads t ON t.id=s.thread AND t.cwd=s.cwd WHERE s.thread=?1",
            )
            .and_then(|mut query| {
                query.query_row([thread], |row| {
                    Ok(if row.get::<_, bool>(0)? {
                        SharedCopy::Inherited
                    } else if row.get::<_, bool>(1)? {
                        SharedCopy::Delegate
                    } else {
                        SharedCopy::Direct
                    })
                })
            })
            .optional()
            .map_err(|e| format!("could not check the shared copy: {e}"))
    }

    pub(crate) fn check_kept_copy(&self, thread: &str) -> Result<(), ProjectError> {
        let row = self
            .conn
            .query_row(
                "SELECT coalesce(t.copy_id,s.copy_id),t.cwd FROM threads t
                 LEFT JOIN shared_copy_folders s ON s.thread=t.id AND s.cwd=t.cwd WHERE t.id=?1",
                [thread],
                |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((id, cwd)) = row {
            if let Some(id) = id {
                self.copy_available(&id)?;
            } else if cwd.contains("/copies/c-")
                && let Some((id, _)) = self.copy_id_in_path(&cwd)?
            {
                self.copy_available(&id)?;
            }
        }
        Ok(())
    }

    fn copy_reserved(&self, id: &str, caller: Option<&str>) -> Result<bool, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM launch_requests WHERE preparing_copy=?1 AND caller<>?2)",
            params![id, caller.unwrap_or_default()],
            |row| row.get(0),
        )?)
    }

    pub(in crate::store::threads) fn check_copy_reservation(
        &self,
        id: &str,
        caller: Option<&str>,
    ) -> Result<(), ProjectError> {
        self.copy_available(id)?;
        if self.copy_reserved(id, caller)? {
            return Err(invalid(
                "Another caller reserved this copy. Retry the original launch or choose another copy.",
            ));
        }
        Ok(())
    }

    pub(in crate::store::threads) fn check_direct_folder<'a>(
        &self,
        folders: impl IntoIterator<Item = &'a Folder>,
    ) -> Result<(), ProjectError> {
        let copies = self.copies_directory()?;
        for folder in folders {
            let path = Path::new(&folder.path);
            if path.parent() != Some(&copies) {
                continue;
            }
            let id = path.file_name().and_then(|name| name.to_str());
            if !self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_copies c WHERE c.id=?1
                    AND json_extract(c.details,'$.working.identity')=?2
                    AND json_extract(c.details,'$.working.path')=?3
                    AND json_extract(c.setup,'$') IS NOT 'removed' AND json_extract(c.setup,'$.removing') IS NULL
                    AND json_extract(c.setup,'$.attempt') IS NULL AND json_extract(c.setup,'$.task') IS NULL
                    AND NOT EXISTS(SELECT 1 FROM threads WHERE copy_id=c.id)
                    AND NOT EXISTS(SELECT 1 FROM launch_requests WHERE preparing_copy=c.id))",
                params![id, folder.identity, folder.path],
                |row| row.get::<_, bool>(0),
            )? {
                return Err(ProjectError::Filesystem(
                    "This copy is unavailable for a direct start. Return to its thread or choose another folder."
                        .into(),
                ));
            }
        }
        Ok(())
    }

    pub(crate) fn other_working_folders(
        &self,
        copy: &ProjectCopy,
        caller: Option<&str>,
    ) -> Result<Option<BTreeSet<String>>, ProjectError> {
        self.copy_available(&copy.id)?;
        if self.conn.query_row(
            &format!("SELECT EXISTS(SELECT 1 FROM threads WHERE {USES_COPY})"),
            params![copy.id, copy.working.path],
            |row| row.get::<_, bool>(0),
        )? {
            return Ok(None);
        }
        let setup = self.copy_setup(copy)?;
        if matches!(setup, Some(CopySetup::Task(_))) {
            return Err(invalid(COPY_FOR_TASK));
        }
        if caller.is_some() || !matches!(setup, Some(CopySetup::Attempt { .. })) {
            self.check_copy_reservation(&copy.id, caller)?;
        }
        super::saved_working_folders(&self.conn).map(Some)
    }

    fn owned_copy_folder_matches(
        &self,
        thread: &str,
        copy_id: Option<&str>,
        folders: &[Folder],
    ) -> Result<Option<bool>, ProjectError> {
        Ok(self
            .conn
            .query_row(
                "SELECT t.project_state='chosen' AND t.cwd IS ?2,
                    coalesce(l.folder_fingerprint,f.folder_fingerprint)
             FROM threads t LEFT JOIN thread_launches l ON l.thread=t.id LEFT JOIN thread_forks f ON f.thread_id=t.id
             WHERE t.id=?1 AND t.copy_id IS NOT NULL AND (?3 IS NULL OR t.copy_id=?3)",
                params![thread, folders.first().map(|folder| &folder.path), copy_id],
                |row| Ok(row.get(0)? && row.get::<_, Option<_>>(1)? == Some(FolderFingerprint::checked(folders))),
            )
            .optional()?)
    }

    pub(in crate::store) fn copy_id_in_path(&self, cwd: &str) -> Result<Option<(String, bool)>, ProjectError> {
        let copies = self.copies_directory()?;
        let Ok(relative) = Path::new(cwd).strip_prefix(&copies) else {
            return Ok(None);
        };
        let mut parts = relative.components();
        let Some(first) = parts.next() else {
            return Ok(None);
        };
        let std::path::Component::Normal(name) = first else {
            return Err(copy_mismatch());
        };
        let mut exact_root = true;
        for part in parts {
            if !matches!(part, std::path::Component::Normal(_)) {
                return Err(copy_mismatch());
            }
            exact_root = false;
        }
        let id = name.to_str().ok_or_else(copy_mismatch)?;
        Ok(Some((id.to_owned(), exact_root)))
    }

    pub(crate) fn delegates_copy(&self, cwd: &str) -> Result<Option<ProjectCopy>, ProjectError> {
        let Ok(Some((id, _))) = self.copy_id_in_path(cwd) else {
            return Ok(None);
        };
        let details = self
            .conn
            .query_row(
                "SELECT details FROM project_copies WHERE id=?1 AND json_array_length(details,'$.from')>0
               AND json_extract(setup,'$') IS NOT 'removed' AND json_extract(setup,'$.removing') IS NULL",
                [id],
                |row| row.get::<_, String>(0),
            )
            .optional()?;
        details.as_deref().map(read_copy).transpose()
    }

    fn copy_by_id(&self, id: &str) -> Result<Box<ProjectCopy>, ProjectError> {
        let project: String = self
            .conn
            .query_row("SELECT project FROM project_copies WHERE id=?1", [id], |row| row.get(0))
            .optional()?
            .ok_or_else(copy_mismatch)?;
        self.managed_copy(&project, id)
    }

    fn delegate_copy_with_owner(&self, thread: &str) -> Result<Option<DelegateCopy>, ProjectError> {
        let Some((parent, cwd, folder_id, independent)) = self
            .conn
            .query_row(
                &format!(
                    "{} SELECT r.parent_thread,r.cwd,r.folder_id,r.independent
                     FROM delegates r JOIN threads c ON c.id=r.child_thread
                     WHERE r.child_thread=?1 AND c.cwd=r.cwd",
                    crate::store::threads::DELEGATE_THREADS
                ),
                [thread],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let Some((id, exact_root)) = self.copy_id_in_path(&cwd)? else {
            return Ok(None);
        };
        let owner = self.copy_owner(thread)?;
        let copy = match owner.as_deref().filter(|_| !independent) {
            Some(owner) => self.thread_copy(owner)?.ok_or_else(copy_mismatch)?,
            None => self.copy_by_id(&id)?,
        };
        let matches_copy = if exact_root {
            copy.id == id && Path::new(&copy.working.path) == Path::new(&cwd) && folder_id == copy.working.identity
        } else {
            copy.id == id && Path::new(&cwd).starts_with(&copy.working.path)
        };
        if !matches_copy {
            return Err(copy_mismatch());
        }
        Ok(Some(DelegateCopy {
            parent,
            owner,
            cwd,
            folder_id,
            independent,
            exact_root,
            copy,
        }))
    }

    fn direct_copy(&self, thread: &str) -> Result<Option<(Box<ProjectCopy>, bool)>, ProjectError> {
        let Some((cwd, shared)) = self
            .conn
            .query_row(
                "SELECT t.cwd,s.copy_id FROM threads t LEFT JOIN shared_copy_folders s ON s.thread=t.id AND s.cwd=t.cwd
                 WHERE t.id=?1 AND t.copy_id IS NULL",
                [thread],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)),
            )
            .optional()?
        else {
            return Ok(None);
        };
        let copy = self.copy_in_path(&cwd)?;
        if let Some(id) = shared
            && copy.as_ref().is_none_or(|(copy, _)| copy.id != id)
        {
            return Err(copy_mismatch());
        }
        Ok(copy)
    }

    pub(crate) fn copy_in_path(&self, cwd: &str) -> Result<Option<(Box<ProjectCopy>, bool)>, ProjectError> {
        let Some((id, exact_root)) = self.copy_id_in_path(cwd)? else {
            return Ok(None);
        };
        let copy = self.copy_by_id(&id)?;
        let matches_copy = if exact_root {
            Path::new(&copy.working.path) == Path::new(cwd)
        } else {
            Path::new(cwd).starts_with(&copy.working.path)
        };
        if !matches_copy {
            return Err(copy_mismatch());
        }
        Ok(Some((copy, exact_root)))
    }

    fn direct_parent_matches(&self, parent: &str, cwd: &str, folders: &[Folder]) -> Result<bool, ProjectError> {
        let Some(current) = self
            .conn
            .query_row(
                "SELECT cwd,project_id,project_choices,project_state FROM threads
                 WHERE id=?1 AND copy_id IS NULL AND cwd=?2",
                params![parent, cwd],
                |r| {
                    Ok(super::Membership {
                        cwd: r.get(0)?,
                        owner: r.get(1)?,
                        choices: r.get(2)?,
                        state: r.get(3)?,
                    })
                },
            )
            .optional()?
        else {
            return Ok(false);
        };
        current.matches_folders(&self.conn, folders)
    }

    pub(super) fn copy_folder_matches(&self, thread: &str, folders: &[Folder]) -> Result<Option<bool>, ProjectError> {
        if let Some(owned) = self.owned_copy_folder_matches(thread, None, folders)? {
            return Ok(Some(owned));
        }
        if let Some((parent, copy, saved, current)) = self
            .conn
            .query_row(
                "SELECT s.parent,w.copy_id,w.folder_fingerprint,
                    s.child IS NULL OR c.cwd=s.cwd AND (c.project_id IS NULL OR c.project_id=b.project AND c.project_state='chosen')
                    AND (s.independent OR p.cwd IS s.cwd AND p.project_id IS c.project_id)
             FROM shared_copy_folders w JOIN threads c ON c.id=w.thread AND c.cwd=w.cwd
             JOIN project_copies b ON b.id=w.copy_id LEFT JOIN thread_sides s ON s.child=c.id
             LEFT JOIN threads p ON p.id=s.parent WHERE w.thread=?1",
                [thread],
                |row| {
                    Ok((
                        row.get::<_, Option<String>>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, FolderFingerprint>(2)?,
                        row.get::<_, bool>(3)?,
                    ))
                },
            )
            .optional()?
        {
            if !current || saved != FolderFingerprint::checked(folders) {
                return Ok(Some(false));
            }
            if let Some(parent) = &parent {
                if let Some(owned) = self.owned_copy_folder_matches(parent, Some(&copy), folders)? {
                    self.check_direct_folder(folders.iter().skip(1))?;
                    return Ok(Some(owned));
                }
                self.check_direct_folder(folders)?;
                return Ok(Some(true));
            }
        }
        if let Some(delegate) = self.delegate_copy_with_owner(thread)? {
            let working_ok = folders.first().is_some_and(|folder| {
                Path::new(&folder.path) == Path::new(&delegate.cwd) && delegate.folder_id == folder.identity
            }) && if delegate.exact_root {
                folders
                    .first()
                    .is_some_and(|folder| delegate.copy.working.is(&folder.path, &folder.identity))
            } else {
                folders
                    .iter()
                    .any(|folder| delegate.copy.working.is(&folder.path, &folder.identity))
            };
            let owner = delegate.owner.as_deref().unwrap_or(&delegate.parent);
            let owner_ok =
                if let Some(owned) = self.owned_copy_folder_matches(owner, Some(&delegate.copy.id), folders)? {
                    self.check_direct_folder(folders.iter().skip(1))?;
                    owned
                } else {
                    self.check_direct_folder(folders)?;
                    delegate.independent
                        || match self.copy_folder_matches(&delegate.parent, folders)? {
                            Some(held) => held,
                            None => self.direct_parent_matches(&delegate.parent, &delegate.cwd, folders)?,
                        }
                };
            return Ok(Some(working_ok && owner_ok));
        }
        self.check_direct_folder(folders)?;
        Ok(None)
    }

    pub(crate) fn copy_folder_path_matches(
        &self,
        cwd: &str,
        folders: &[Folder],
        checked_copy: bool,
    ) -> Result<bool, ProjectError> {
        let copies = self.copies_directory()?;
        let in_copies = folders
            .iter()
            .any(|folder| Path::new(&folder.path).parent() == Some(copies.as_path()));
        if !in_copies {
            return Ok(true);
        }
        Ok(checked_copy
            && folders
                .first()
                .is_some_and(|checked| Path::new(&checked.path) == Path::new(cwd)))
    }

    pub(crate) fn copy_threads(&self, copy: &ProjectCopy) -> Result<Vec<CopyUser>, ProjectError> {
        let mut stmt = self.conn.prepare_cached(&format!(
            "SELECT id,title FROM threads WHERE {USES_COPY} ORDER BY copy_id IS NULL,archived,id"
        ))?;
        let rows = stmt.query_map(params![copy.id, copy.working.path], |r| {
            Ok(CopyUser {
                thread: r.get(0)?,
                title: r.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn copy_for_thread(&self, thread: &str) -> Result<Option<(Box<ProjectCopy>, bool)>, ProjectError> {
        if let Some(copy) = self.thread_copy(thread)? {
            return Ok(Some((copy, true)));
        }
        if let Some(delegate) = self.delegate_copy_with_owner(thread)? {
            return Ok(Some((delegate.copy, delegate.exact_root)));
        }
        self.direct_copy(thread)
    }

    pub(crate) fn copy_source_visible(&self, copy: &ProjectCopy) -> Result<bool, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects p JOIN project_folders f ON f.project=p.id
             WHERE p.id=?1 AND p.visibility='visible' AND p.archive_id IS NULL
               AND f.path=?2 AND f.identity=?3 AND NOT f.missing)",
            params![copy.project, copy.source.path, copy.source.identity],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn in_another_project(&self, thread: &str, copy: &ProjectCopy) -> Result<bool, ProjectError> {
        Ok(self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE id=?1 AND project_id!=?2)",
            [thread, &copy.project],
            |row| row.get(0),
        )?)
    }

    pub(crate) fn thread_copy(&self, thread: &str) -> Result<Option<Box<ProjectCopy>>, ProjectError> {
        let Some((id, project, cwd, identity)) = self
            .conn
            .query_row(
                "SELECT t.copy_id,t.project_id,t.cwd,coalesce(l.folder_identity,f.folder_identity) FROM threads t
             LEFT JOIN thread_launches l ON l.thread=t.id LEFT JOIN thread_forks f ON f.thread_id=t.id
             WHERE t.id=?1 AND t.copy_id IS NOT NULL",
                [thread],
                |row| {
                    Ok((
                        row.get::<_, String>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, String>(2)?,
                        row.get::<_, String>(3)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        let copy = self.managed_copy(&project, &id)?;
        if !copy.working.is(&cwd, &identity) {
            return Err(copy_mismatch());
        }
        Ok(Some(copy))
    }

    pub(crate) fn forget_unpublished_copy(&self, id: &str, folder: &str) -> Result<(), ProjectError> {
        self.with_full_sync(|| {
            self.conn.execute(
                "DELETE FROM project_copies WHERE id=?1 AND json_extract(details,'$.working.identity')=?2",
                [id, folder],
            )?;
            Ok(())
        })
    }

    pub(crate) fn project_copies(
        &self,
        query: &ProjectCopies,
        pending: &[&str],
        with_held_for_tasks: bool,
    ) -> Result<CopyPage, ProjectError> {
        let pending = encode(&pending)?;
        if !self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)",
            [&query.project],
            |r| r.get(0),
        )? {
            return Err(invalid("Choose an existing project."));
        }
        let sequence = |id: &str| -> Result<i64, ProjectError> {
            self.conn
                .query_row(
                    "SELECT sequence FROM project_copies WHERE project=?1 AND id=?2
                     AND json_extract(setup,'$') IS NOT 'removed' AND json_extract(setup,'$.removing') IS NULL
                     AND request_key NOT IN (SELECT value FROM json_each(?3))",
                    params![query.project, id, pending],
                    |row| row.get(0),
                )
                .optional()?
                .ok_or_else(|| invalid("Choose a copy listed for this project."))
        };
        let (lower, upper) = match (&query.id, &query.before) {
            (Some(_), Some(_)) => return Err(invalid("Choose one copy or a page of copies.")),
            (Some(id), None) => {
                let n = sequence(id)?;
                (n, n)
            }
            (None, before) => (
                0,
                before.as_deref().map(sequence).transpose()?.map_or(i64::MAX, |n| n - 1),
            ),
        };
        let mut statement = self.conn.prepare(
            "SELECT details FROM project_copies WHERE project=?1 AND sequence BETWEEN ?2 AND ?3
             AND json_extract(setup,'$') IS NOT 'removed' AND json_extract(setup,'$.removing') IS NULL
             AND request_key NOT IN (SELECT value FROM json_each(?5))
             AND (?6 OR json_extract(setup,'$.task') IS NULL)
             AND (?7 OR NOT EXISTS(SELECT 1 FROM threads c JOIN tasks t ON t.child_thread=c.id
                 WHERE c.copy_id=project_copies.id AND NOT c.archived AND NOT EXISTS(SELECT 1 FROM promotions WHERE child_thread=c.id)))
             ORDER BY sequence DESC LIMIT ?4",
        )?;
        let mut rows = statement.query(params![
            query.project,
            lower,
            upper,
            PAGE_SIZE as i64 + 1,
            pending,
            with_held_for_tasks,
            query.id.is_some()
        ])?;
        let mut copies = Vec::new();
        while let Some(row) = rows.next()? {
            copies.push(read_copy(&row.get::<_, String>(0)?)?);
        }
        let before = if copies.len() > PAGE_SIZE {
            copies.pop();
            copies.last().map(|copy| copy.id.clone())
        } else {
            None
        };
        Ok(CopyPage { copies, before })
    }
}
