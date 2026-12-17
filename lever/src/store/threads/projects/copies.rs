use super::Store;
use crate::project::actions::CopySetup;
use crate::project::copies::{CopyPage, CopyPlan};
use crate::project::{Folder, FolderFingerprint, ProjectError};
use crowbar_protocol::lever::{CopyFolder, CreateProjectCopy, ProjectCopies, ProjectCopy};
use rusqlite::{OptionalExtension, params};
use std::collections::{BTreeSet, HashSet};
use std::path::{Path, PathBuf};

const PAGE_SIZE: usize = 16;

fn invalid(message: &str) -> ProjectError {
    ProjectError::Invalid(message.into())
}

fn read_copy(details: &str) -> Result<ProjectCopy, ProjectError> {
    serde_json::from_str(details).map_err(|_| ProjectError::Storage("Could not read the saved copy.".into()))
}

fn encode(value: &impl serde::Serialize) -> Result<String, ProjectError> {
    serde_json::to_string(value).map_err(|_| ProjectError::Storage("Could not record the copy choices.".into()))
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

    pub(crate) fn copies_directory(&self) -> Result<PathBuf, ProjectError> {
        let state = self
            .path()
            .parent()
            .ok_or_else(|| ProjectError::Storage("Missing Lever state folder.".into()))?;
        Ok(std::path::absolute(state)?.join("copies"))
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
        if let Some(branch) = &request.branch
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_copies WHERE source_identity=?1 AND branch=?2)",
                params![source.identity, branch],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Err(invalid(
                "Another copy already uses this branch. Choose a different name.",
            ));
        }
        let state = self
            .path()
            .parent()
            .ok_or_else(|| ProjectError::Storage("Missing Lever state folder.".into()))?;
        Ok(CopyPlan::New {
            source,
            state: state.to_owned(),
        })
    }

    pub(crate) fn save_copy(&self, request: &CreateProjectCopy, copy: &ProjectCopy) -> Result<(), ProjectError> {
        if self.copy_source(&request.project, request.folder.as_deref())? != copy.source {
            return Err(invalid(
                "The project's folders changed. Check the source before trying again.",
            ));
        }
        self.conn.execute(
            "INSERT INTO project_copies(id,project,request_key,request,source_identity,branch,details)
             VALUES (?1,?2,?3,?4,?5,?6,?7)",
            params![
                copy.id,
                request.project,
                request.key,
                encode(request)?,
                copy.source.identity,
                copy.git.as_ref().map(|git| &git.branch),
                encode(copy)?
            ],
        )?;
        Ok(())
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

    pub(in crate::store::threads) fn check_copy_reservation(
        &self,
        id: &str,
        caller: Option<&str>,
    ) -> Result<(), ProjectError> {
        if self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM launch_requests WHERE preparing_copy=?1 AND caller<>?2)",
            params![id, caller.unwrap_or_default()],
            |row| row.get::<_, bool>(0),
        )? {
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
                    AND json_extract(c.setup,'$.attempt') IS NULL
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
        let below = format!("{}/", copy.working.path);
        let (claimed, next_path) = self.conn.query_row(
            "SELECT EXISTS(SELECT 1 FROM threads WHERE copy_id=?1 OR cwd=?2),
             (SELECT cwd FROM threads WHERE cwd>=?3 ORDER BY cwd LIMIT 1)",
            params![copy.id, copy.working.path, below],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, Option<String>>(1)?)),
        )?;
        if claimed || next_path.is_some_and(|path| path.starts_with(&below)) {
            return Ok(None);
        }
        if caller.is_some() || !matches!(self.copy_setup(copy)?, Some(CopySetup::Attempt { .. })) {
            self.check_copy_reservation(&copy.id, caller)?;
        }
        super::saved_working_folders(&self.conn).map(Some)
    }

    pub(super) fn copy_folder_matches(&self, thread: &str, folders: &[Folder]) -> Result<Option<bool>, ProjectError> {
        let fingerprint = FolderFingerprint::checked(folders);
        let owned = self
            .conn
            .query_row(
                "SELECT t.project_state='chosen' AND t.cwd=?2 AND l.folder_fingerprint=?3
             FROM threads t JOIN thread_launches l ON l.thread=t.id
             WHERE t.id=?1 AND t.copy_id IS NOT NULL",
                params![thread, folders.first().map(|folder| &folder.path), fingerprint.bytes()],
                |row| row.get(0),
            )
            .optional()?;
        if owned.is_none() {
            self.check_direct_folder(folders)?;
        }
        Ok(owned)
    }

    pub(crate) fn thread_copy(&self, thread: &str) -> Result<Option<Box<ProjectCopy>>, ProjectError> {
        let Some((id, project, cwd, identity)) = self
            .conn
            .query_row(
                "SELECT t.copy_id,t.project_id,t.cwd,l.folder_identity FROM threads t
             LEFT JOIN thread_launches l ON l.thread=t.id WHERE t.id=?1 AND t.copy_id IS NOT NULL",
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
        if copy.working.path != cwd || copy.working.identity != identity {
            return Err(invalid("The thread no longer matches its copy. Check its location."));
        }
        Ok(Some(copy))
    }

    pub(crate) fn forget_unpublished_copy(&self, id: &str) -> Result<(), ProjectError> {
        self.conn.execute("DELETE FROM project_copies WHERE id=?1", [id])?;
        Ok(())
    }

    pub(crate) fn project_copies(
        &self,
        query: &ProjectCopies,
        pending: Option<&str>,
    ) -> Result<CopyPage, ProjectError> {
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
                    "SELECT sequence FROM project_copies WHERE project=?1 AND id=?2 AND request_key IS NOT ?3",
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
            "SELECT details FROM project_copies WHERE project=?1 AND sequence BETWEEN ?2 AND ?3 AND request_key IS NOT ?5
             ORDER BY sequence DESC LIMIT ?4",
        )?;
        let mut rows = statement.query(params![query.project, lower, upper, PAGE_SIZE as i64 + 1, pending])?;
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
