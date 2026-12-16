use super::Store;
use crate::project::ProjectError;
use crate::project::copies::{CopyPage, CopyPlan};
use crowbar_protocol::lever::{CopyFolder, CreateProjectCopy, ProjectCopies, ProjectCopy};
use rusqlite::{OptionalExtension, params};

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
    fn copy_source(&self, request: &CreateProjectCopy) -> Result<CopyFolder, ProjectError> {
        self.conn
            .query_row(
                "SELECT path,identity FROM project_folders
             WHERE project=?1 AND ((?2 IS NULL AND main=1) OR path=?2)",
                params![request.project, request.folder],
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
        let source = self.copy_source(request)?;
        let saved = self
            .conn
            .query_row(
                "SELECT request,details FROM project_copies WHERE project=?1 AND request_key=?2",
                params![request.project, request.key],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()?;
        if let Some((choices, details)) = saved {
            let copy = read_copy(&details)?;
            if choices != encode(request)? || copy.source != source {
                return Err(invalid(
                    "This key belongs to a different copy. Check the choices or use a new key.",
                ));
            }
            return Ok(CopyPlan::Existing(Box::new(copy)));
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
        if self.copy_source(request)? != copy.source {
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
