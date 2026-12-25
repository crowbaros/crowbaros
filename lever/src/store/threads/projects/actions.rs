use super::copies::COPY_FOR_TASK;
use super::{ProjectError, Store, projects, read_start, switches_column};
use crate::project::actions::{ActionProject, CopySetup};
use crowbar_protocol::lever::{CopyFolder, ListProjects, ProjectCopy, ProjectIcon, ProjectScript, ProjectSummary};
use rusqlite::{Connection, OptionalExtension, params};

fn storage() -> ProjectError {
    ProjectError::Storage("Could not read or save the project actions.".into())
}

fn project(conn: &Connection, id: &str) -> Result<ActionProject, ProjectError> {
    let mut statement = conn.prepare_cached(
        "SELECT p.name,p.pinned,p.default_instance,p.default_model,p.default_effort,p.default_mode,
                p.default_workspace,p.scripts,p.trusted_setup,f.path,f.identity,p.icon,p.default_switches
         FROM projects p JOIN project_folders f ON p.id=f.project AND f.main=1 WHERE p.id=?1",
    )?;
    let mut rows = statement.query([id])?;
    let row = rows
        .next()?
        .ok_or_else(|| ProjectError::Invalid("Choose an existing project.".into()))?;
    let mut folders =
        conn.prepare_cached("SELECT path,identity FROM project_folders WHERE project=?1 AND main=0 ORDER BY rowid")?;
    let additional = folders.query_map([id], |row| {
        Ok(CopyFolder {
            path: row.get(0)?,
            identity: row.get(1)?,
        })
    })?;
    Ok(ActionProject {
        id: id.to_owned(),
        name: row.get(0)?,
        pinned: row.get(1)?,
        icon: ProjectIcon::from(row.get::<_, String>(11)?),
        defaults: read_start(row)?,
        workspace: row.get(6)?,
        scripts: serde_json::from_str(&row.get::<_, String>(7)?).map_err(|_| storage())?,
        grants: serde_json::from_str(&row.get::<_, String>(8)?).map_err(|_| storage())?,
        primary: CopyFolder {
            path: row.get(9)?,
            identity: row.get(10)?,
        },
        folders: additional.collect::<rusqlite::Result<_>>()?,
    })
}

pub(super) fn relocate(conn: &Connection, id: &str, from: &str, to: &str) -> Result<(), ProjectError> {
    let saved: String = conn.query_row("SELECT scripts FROM projects WHERE id=?1", [id], |row| row.get(0))?;
    let mut scripts: Vec<ProjectScript> = serde_json::from_str(&saved).map_err(|_| storage())?;
    for folder in scripts.iter_mut().filter_map(|script| script.folder.as_mut()) {
        if folder == from {
            to.clone_into(folder);
        }
    }
    conn.execute(
        "UPDATE projects SET scripts=?2 WHERE id=?1",
        params![id, serde_json::to_string(&scripts).map_err(|_| storage())?],
    )?;
    Ok(())
}

impl Store {
    pub(crate) fn action_project(&self, id: &str) -> Result<ActionProject, ProjectError> {
        project(&self.conn, id)
    }

    pub(crate) fn action_copy(&self, project: &str, path: &str, pending: &[&str]) -> Result<ProjectCopy, ProjectError> {
        let id: String = self
            .conn
            .query_row(
                "SELECT id FROM project_copies WHERE project=?1 AND request_key NOT IN (SELECT value FROM json_each(?2))
             AND json_extract(details,'$.working.path')=?3",
                params![project, serde_json::to_string(pending).map_err(|_| storage())?, path],
                |row| row.get(0),
            )
            .optional()?
            .ok_or_else(|| ProjectError::Invalid("Choose a managed copy listed for this project.".into()))?;
        let copy = self.managed_copy(project, &id)?;
        if matches!(self.copy_setup(&copy)?, Some(CopySetup::Task(_))) {
            return Err(ProjectError::Invalid(COPY_FOR_TASK.into()));
        }
        Ok(*copy)
    }

    pub(crate) fn save_action_project(
        &self,
        expected: &ActionProject,
        next: &ActionProject,
    ) -> Result<Vec<ProjectSummary>, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        super::require_unarchived(&tx, &expected.id)?;
        if next.id != expected.id || project(&tx, &expected.id)? != *expected {
            return Err(ProjectError::Invalid(
                "The project changed. Review it and try again.".into(),
            ));
        }
        tx.execute(
            "UPDATE projects SET name=?2,pinned=?3,default_instance=?4,default_model=?5,
             default_effort=?6,default_mode=?7,scripts=?8,trusted_setup=?9,icon=?10,
             default_switches=?11 WHERE id=?1",
            params![
                next.id,
                next.name,
                next.pinned,
                next.defaults.instance,
                next.defaults.model,
                next.defaults.effort,
                next.defaults.mode,
                serde_json::to_string(&next.scripts).map_err(|_| storage())?,
                serde_json::to_string(&next.grants).map_err(|_| storage())?,
                next.icon.as_str(),
                switches_column(&next.defaults.switches)
            ],
        )?;
        let saved = projects(&tx, Some(true))?;
        tx.commit()?;
        Ok(saved)
    }

    pub(crate) fn project_page(
        &self,
        request: &ListProjects,
        owner: Option<&str>,
        limit: u32,
    ) -> Result<Vec<(String, usize)>, ProjectError> {
        let mut statement = self.conn.prepare_cached(
            "SELECT p.id,COUNT(t.id)
             FROM projects p LEFT JOIN threads t ON p.id=t.project_id AND t.archived=0
             WHERE ((?1 IS NULL AND p.visibility='visible') OR p.id=?1) AND (NOT ?2 OR p.pinned)
             AND (?3 IS NULL OR instr(lower(p.name), lower(?3)) OR instr(lower(p.id),lower(?3))
                 OR EXISTS(SELECT 1 FROM project_folders f WHERE f.project=p.id AND instr(lower(f.path),lower(?3))))
             GROUP BY p.id ORDER BY p.pinned DESC,MAX(t.updated_at) DESC,p.rowid DESC LIMIT ?4 OFFSET ?5",
        )?;
        let rows = statement.query_map(
            params![
                owner,
                request.pinned_only,
                request.search,
                limit,
                request.cursor.unwrap_or_default()
            ],
            |row| Ok((row.get(0)?, row.get::<_, u32>(1)? as usize)),
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
}
