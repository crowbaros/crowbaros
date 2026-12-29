mod actions;
mod archive;
mod copies;
mod moves;
mod notes;

pub(crate) use notes::NoteFilter;
pub(super) use notes::has_message;

use super::{HistoryAccess, LaunchProject, Store, ThreadPlace, ThreadSummary, read_switches, switches_column};
use crate::project::{Folder, PreparedProject, ProjectError, ProjectMaker, ProjectPaths};
use crate::store::CopyAdmission;
use crate::sys;
use crowbar_protocol::lever::{
    CopyFolder, DirectoryIdentity, LaunchWorkspace, ProjectIcon, ProjectStart, ProjectSummary, SetProjectStart,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

impl From<rusqlite::Error> for ProjectError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(format!("Could not save or read project details. {error}"))
    }
}

fn read_start(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectStart> {
    Ok(ProjectStart {
        instance: row.get("default_instance")?,
        model: row.get("default_model")?,
        effort: row.get("default_effort")?,
        mode: row.get("default_mode")?,
        switches: read_switches(row, "default_switches")?,
    })
}

fn project_start(conn: &Connection, id: &str) -> Result<(String, ProjectStart), ProjectError> {
    conn.prepare_cached(
        "SELECT f.path,p.default_instance,p.default_model,p.default_effort,p.default_mode,p.default_switches
         FROM project_folders f
         JOIN projects p ON p.id=f.project WHERE f.project=?1 AND f.main=1 AND p.archive_id IS NULL",
    )?
    .query_row([id], |row| Ok((row.get(0)?, read_start(row)?)))
    .optional()?
    .ok_or_else(|| ProjectError::Invalid("Choose an existing project.".into()))
}

fn projects(conn: &Connection, visible: Option<bool>) -> Result<Vec<ProjectSummary>, ProjectError> {
    let mut query = conn.prepare(
        "SELECT p.id,p.name,f.path,f.main,f.identity,p.pinned,p.icon,
                p.default_instance,p.default_model,p.default_effort,p.default_mode,p.default_switches,p.archive_id
         FROM projects p JOIN project_folders f ON f.project=p.id
         WHERE ?1 IS NULL OR (p.visibility='visible')=?1
         ORDER BY p.rowid,f.main DESC,f.rowid",
    )?;
    let mut rows = query.query([visible])?;
    let mut list: Vec<ProjectSummary> = Vec::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let path: String = row.get(2)?;
        let identity = DirectoryIdentity(row.get(4)?);
        if row.get::<_, bool>(3)? {
            list.push(ProjectSummary {
                archive: row.get("archive_id")?,
                start: read_start(row)?,
                id,
                name: row.get(1)?,
                pinned: row.get(5)?,
                icon: ProjectIcon::from(row.get::<_, String>(6)?),
                primary: path.clone(),
                folder_identities: BTreeMap::from([(path, identity)]),
                folders: Vec::new(),
            });
        } else if let Some(project) = list.last_mut().filter(|p| p.id == id) {
            project.folder_identities.insert(path.clone(), identity);
            project.folders.push(path);
        } else {
            return Err(ProjectError::Storage("Missing primary project folder.".into()));
        }
    }
    Ok(list)
}

fn register(conn: &Connection, folder: &Folder, add_to: Option<&str>) -> Result<String, ProjectError> {
    let mut query = conn.prepare("SELECT project,identity,path FROM project_folders WHERE identity=?1 OR path=?2")?;
    let mut rows = query.query(params![folder.identity, folder.path])?;
    let mut owners = Vec::new();
    while let Some(row) = rows.next()? {
        if !folder.is(&row.get::<_, String>(2)?, &row.get::<_, String>(1)?) {
            return Err(ProjectError::Filesystem(
                "This project folder moved or was replaced. Check its location.".into(),
            ));
        }
        let id: String = row.get(0)?;
        if add_to == Some(&id) {
            return Ok(id);
        }
        owners.push(id);
    }
    let id = if let Some(id) = add_to {
        if !conn.query_row("SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1)", [id], |r| r.get(0))? {
            return Err(ProjectError::Invalid("Choose an existing project.".into()));
        }
        id.to_owned()
    } else {
        match owners.len() {
            1 => return Ok(owners.remove(0)),
            0 => {}
            _ => {
                return Err(ProjectError::Invalid(
                    "Several projects share this folder. Choose a listed project or use Recover projects to restore a hidden one.".into(),
                ));
            }
        }
        let name = Path::new(&folder.path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&folder.path);
        let id = format!("p-{}", sys::random_hex(12));
        conn.execute("INSERT INTO projects (id,name) VALUES (?1,?2)", params![id, name])?;
        id
    };
    conn.execute(
        "INSERT INTO project_folders (project,path,identity,main) VALUES (?1,?2,?3,?4)",
        params![id, folder.path, folder.identity, add_to.is_none()],
    )?;
    conn.execute(
        "UPDATE threads SET project_state='pending' WHERE project_state IN ('matched','unavailable')",
        [],
    )?;
    Ok(id)
}

fn candidates<'a>(
    conn: &Connection,
    folders: impl IntoIterator<Item = &'a Folder>,
) -> Result<Vec<String>, ProjectError> {
    let mut matches = BTreeSet::new();
    let mut query = conn.prepare_cached("SELECT project FROM project_folders WHERE path=?2 AND identity=?1")?;
    for folder in folders {
        let rows = query.query_map(params![folder.identity, folder.path], |r| r.get::<_, String>(0))?;
        for row in rows {
            matches.insert(row?);
        }
    }
    Ok(matches.into_iter().collect())
}

fn visible_project(conn: &Connection, id: &str) -> Result<bool, ProjectError> {
    Ok(conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND visibility='visible')",
        [id],
        |row| row.get(0),
    )?)
}

fn require_unarchived(conn: &Connection, id: &str) -> Result<(), ProjectError> {
    if conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM projects WHERE id=?1 AND archive_id IS NOT NULL)",
        [id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(ProjectError::Invalid(
            "Restore this project from Archived before changing it.".into(),
        ));
    }
    Ok(())
}

fn saved_working_folders(conn: &Connection) -> Result<BTreeSet<String>, ProjectError> {
    let mut query = conn.prepare_cached("SELECT DISTINCT cwd FROM threads")?;
    let paths = query.query_map([], |row| row.get(0))?;
    Ok(paths.collect::<rusqlite::Result<_>>()?)
}

struct Membership {
    cwd: String,
    owner: Option<String>,
    choices: Option<String>,
    state: String,
}

impl Membership {
    fn read(conn: &Connection, thread: &str) -> Result<Self, ProjectError> {
        Ok(conn.query_row(
            "SELECT cwd,project_id,project_choices,project_state FROM threads WHERE id=?1",
            [thread],
            |r| {
                Ok(Self {
                    cwd: r.get(0)?,
                    owner: r.get(1)?,
                    choices: r.get(2)?,
                    state: r.get(3)?,
                })
            },
        )?)
    }

    fn matches_folders(&self, conn: &Connection, folders: &[Folder]) -> Result<bool, ProjectError> {
        match (&self.owner, &self.choices) {
            (Some(project), _) => Ok(candidates(conn, folders)?.contains(project)),
            (None, Some(choices)) => Ok(candidates(conn, folders)?.join(",") == *choices),
            (None, None) => Ok(true),
        }
    }

    fn check_agent_choice(&self) -> Result<(), ProjectError> {
        let settled = match self.state.as_str() {
            "matched" => true,
            "chosen" => self.owner.is_some(),
            "pending" => self.owner.is_none(),
            _ => false,
        };
        if settled && self.choices.is_none() {
            Ok(())
        } else {
            Err(ProjectError::needs_choice())
        }
    }
}

pub(super) const AGENT_HISTORY: &str = "WITH eligible AS NOT MATERIALIZED (
    SELECT t.id, CASE WHEN t.project_state IN ('matched','chosen') AND t.project_choices IS NULL
                      THEN t.project_id END AS project,
           (SELECT parent FROM thread_sides WHERE child=t.id AND independent=0) AS beside
      FROM threads t
     WHERE t.archived=0
       AND NOT EXISTS (SELECT 1 FROM tasks WHERE child_thread=t.id)
       AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.id)
)
SELECT t.id, c.project, c.beside=t.id AS parent FROM eligible c, eligible t
 WHERE c.id=?1 AND (c.id=t.id OR (t.beside IS NULL AND (c.beside=t.id OR (c.project=t.project AND c.project<>''
    AND EXISTS (SELECT 1 FROM projects WHERE id=c.project)))))";

impl Store {
    pub(crate) fn agent_history_access(&self, caller: &str, target: &str) -> rusqlite::Result<Option<HistoryAccess>> {
        self.conn
            .prepare_cached(&format!("{AGENT_HISTORY} AND t.id=?2"))?
            .query_row(params![caller, target], |row| {
                if caller == target {
                    Ok(HistoryAccess::OwnThread)
                } else if row.get::<_, Option<bool>>(2)? == Some(true) {
                    Ok(HistoryAccess::Parent)
                } else {
                    row.get(1).map(HistoryAccess::Project)
                }
            })
            .optional()
    }

    pub(crate) fn thread_place(&self, thread: &str) -> rusqlite::Result<Option<(String, Option<String>, ThreadPlace)>> {
        self.conn
            .prepare_cached(
                "SELECT t.title,p.name,CASE WHEN t.project_choices IS NULL THEN t.project_id END,
                        t.project_state='chosen' AND t.project_id IS NOT h.matched,t.cwd,t.harness_instance,
                        COALESCE(h.revision,0)
                   FROM threads t LEFT JOIN projects p
                     ON p.id=t.project_id AND t.project_choices IS NULL AND t.project_state IN ('matched','chosen')
                   LEFT JOIN history_places h ON h.id=t.id
                  WHERE t.id=?1",
            )?
            .query_row([thread], |row| {
                let place = ThreadPlace {
                    project: row.get(2)?,
                    person_chose_project: row.get(3)?,
                    cwd: row.get(4)?,
                    instance: row.get(5)?,
                    revision: row.get(6)?,
                };
                Ok((row.get(0)?, row.get(1)?, place))
            })
            .optional()
    }

    pub(crate) fn agent_history_page(
        &self,
        caller: &str,
        unavailable: &[&str],
        offset: usize,
        limit: usize,
    ) -> Result<(Vec<ThreadSummary>, usize), String> {
        let excluded = serde_json::to_string(unavailable).map_err(|e| e.to_string())?;
        let visible = format!(
            "{AGENT_HISTORY} AND t.id NOT IN (SELECT value FROM json_each(?2))
                             AND c.id NOT IN (SELECT value FROM json_each(?2))"
        );
        let total: i64 = self
            .conn
            .query_row(
                &format!("SELECT COUNT(*) FROM ({visible})"),
                params![caller, excluded],
                |row| row.get(0),
            )
            .map_err(|e| format!("could not count visible threads: {e}"))?;
        let page = self.thread_summaries(
            &format!("t.id IN (SELECT id FROM ({visible}))"),
            params![
                caller,
                excluded,
                limit as i64,
                i64::try_from(offset).unwrap_or(i64::MAX)
            ],
        )?;
        Ok((page, total as usize))
    }

    pub(crate) fn project_start(&self, id: &str) -> Result<(String, ProjectStart), ProjectError> {
        project_start(&self.conn, id)
    }

    pub(crate) fn save_project_start(&self, change: &SetProjectStart) -> Result<Vec<ProjectSummary>, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let (_, current) = project_start(&tx, &change.project)?;
        if current != change.expected {
            return Err(ProjectError::Invalid(
                "The starting choices changed. Check them and try again.".into(),
            ));
        }
        let start = &change.start;
        tx.execute(
            "UPDATE projects SET default_instance=?2,default_model=?3,default_effort=?4,default_mode=?5,
             default_switches=?6 WHERE id=?1",
            params![
                change.project,
                start.instance,
                start.model,
                start.effort,
                start.mode,
                switches_column(&start.switches)
            ],
        )?;
        let saved = projects(&tx, Some(true))?;
        tx.commit()?;
        Ok(saved)
    }

    pub(crate) fn project_for_new_thread(
        &self,
        requested: Option<&str>,
        workspace: Option<&LaunchWorkspace>,
        folders: &[Folder],
    ) -> Result<crate::store::ThreadProject, ProjectError> {
        if let (Some(project), Some(LaunchWorkspace::ExistingCopy { id: Some(id), .. })) = (requested, workspace) {
            return self.project_for_copy(project, id, folders);
        }
        self.check_direct_folder(folders)?;
        if let (Some(project), Some(LaunchWorkspace::Root { .. })) = (requested, workspace) {
            return self.chosen_project(project, folders.first(), false);
        }
        self.starting_project(requested, folders)
    }

    pub(crate) fn outside_projects(&self, folders: &[Folder]) -> Result<bool, ProjectError> {
        Ok(candidates(&self.conn, folders)?.is_empty())
    }

    pub(crate) fn starting_project(
        &self,
        requested: Option<&str>,
        folders: &[Folder],
    ) -> Result<crate::store::ThreadProject, ProjectError> {
        let Some(id) = requested else {
            let mut ids = candidates(&self.conn, folders)?;
            if let [id] = ids.as_slice()
                && !visible_project(&self.conn, id)?
            {
                ids.clear();
            }
            return Ok(crate::store::ThreadProject::Matched(ids));
        };
        self.chosen_project(id, folders.first(), true)
    }

    pub(super) fn chosen_project(
        &self,
        id: &str,
        folder: Option<&Folder>,
        primary: bool,
    ) -> Result<crate::store::ThreadProject, ProjectError> {
        if let Some(root) = folder
            && self.conn.query_row(
                "SELECT EXISTS(SELECT 1 FROM project_folders
                 WHERE project=?1 AND path=?2 AND identity=?3 AND (main OR NOT ?4)
                 AND project IN (SELECT id FROM projects WHERE visibility='visible'))",
                params![id, root.path, root.identity, primary],
                |row| row.get::<_, bool>(0),
            )?
        {
            return Ok(crate::store::ThreadProject::Chosen(id.to_string()));
        }
        Err(ProjectError::Filesystem(
            "The selected project no longer matches this folder. Choose the destination again.".into(),
        ))
    }

    pub(crate) fn project_folder_around(
        &self,
        thread: &str,
        cwd: &str,
        admitted: Option<CopyAdmission<'_>>,
    ) -> Result<Option<(String, CopyFolder)>, ProjectError> {
        let member = Membership::read(&self.conn, thread)?;
        if member.choices.is_some() || matches!(member.state.as_str(), "unavailable" | "opening") {
            return Err(ProjectError::needs_choice());
        }
        let Some(project) = member.owner else {
            return Ok(None);
        };
        if admitted.is_some_and(|admitted| admitted.owner != Some(&project)) {
            return Err(ProjectError::needs_choice());
        }
        let (removed, available) = self.conn.query_row(
            "SELECT visibility='removed',(visibility='visible' OR ?2) AND archive_id IS NULL FROM projects WHERE id=?1",
            params![project, admitted.is_some()],
            |row| Ok((row.get::<_, bool>(0)?, row.get::<_, bool>(1)?)),
        )?;
        if removed && admitted.is_none() {
            return Ok(None);
        }
        let mut folders = self.conn.prepare_cached(
            "SELECT path,identity FROM project_folders WHERE project=?1 AND (NOT missing OR ?2) ORDER BY length(path) DESC",
        )?;
        let mut rows = folders.query(params![project, admitted.is_some()])?;
        let unavailable = || ProjectError::Invalid("The project’s folder is unavailable.".into());
        let root = admitted.and_then(|admitted| admitted.root);
        let mut selected = None;
        while let Some(row) = rows.next()?.filter(|_| available) {
            let path: String = row.get(0)?;
            if !Path::new(cwd).starts_with(&path) || root.is_some_and(|root| root.project.path != path) {
                continue;
            }
            let source = CopyFolder {
                path,
                identity: row.get(1)?,
            };
            if selected.is_some() || admitted.is_some_and(|admitted| !admitted.verifies(&source, None)) {
                return Err(unavailable());
            }
            selected = Some(source);
            if admitted.is_none() || root.is_some() {
                break;
            }
        }
        Ok(Some((project, selected.ok_or_else(unavailable)?)))
    }

    pub(crate) fn projectless_assignment(&self, thread: &str, folders: &[Folder]) -> Result<bool, String> {
        let origin = self.lineage(thread)?.origin;
        let failed = |error: ProjectError| error.message().to_owned();
        let current = Membership::read(&self.conn, &origin).map_err(failed)?;
        if current.owner.is_some() || current.choices.is_some() {
            return Ok(false);
        }
        match current.state.as_str() {
            "chosen" => Ok(true),
            "matched" | "pending" => match candidates(&self.conn, folders).map_err(failed)?.as_slice() {
                [] => Ok(true),
                [only] => self
                    .conn
                    .prepare_cached(
                        "SELECT 1 FROM projects WHERE id=?1 AND visibility='removed' AND archive_id IS NULL",
                    )
                    .and_then(|mut query| query.exists([only]))
                    .map_err(|error| failed(error.into())),
                _ => Ok(false),
            },
            _ => Ok(false),
        }
    }

    pub(crate) fn catalog_folder_matches(&self, thread: &str, folders: &[Folder]) -> Result<bool, ProjectError> {
        if let Some(matches) = self.copy_folder_matches(thread, folders)? {
            return Ok(matches);
        }
        let current = Membership::read(&self.conn, thread)?;
        current.matches_folders(&self.conn, folders)
    }

    pub(crate) fn confirm_change_project(
        &self,
        thread: &str,
        project: &str,
        ancestors: &[Folder],
    ) -> Result<bool, ProjectError> {
        let current = Membership::read(&self.conn, thread)?;
        if current.owner.as_deref() != Some(project) || current.choices.is_some() {
            return Ok(false);
        }
        if current.state != "pending" {
            return Ok(matches!(current.state.as_str(), "matched" | "chosen"));
        }
        if candidates(&self.conn, ancestors)? != [project] {
            return Ok(false);
        }
        Ok(self.conn.execute(
            "UPDATE threads SET project_state='matched' WHERE id=?1 AND project_state='pending' AND project_id=?2",
            params![thread, project],
        )? == 1)
    }

    pub(crate) fn reserved_project_folders(&self) -> Result<Vec<Folder>, ProjectError> {
        let mut query = self.conn.prepare(
            "SELECT path,identity FROM project_folders
             UNION SELECT t.cwd,json_extract(c.details,'$.working.identity') FROM threads t JOIN project_copies c ON c.id=t.copy_id
               WHERE t.copy_id IS NOT NULL
             UNION SELECT json_extract(c.details,'$.working.path'),json_extract(c.details,'$.working.identity')
               FROM launch_requests r JOIN project_copies c ON c.id=r.preparing_copy
               WHERE r.preparing_copy IS NOT NULL",
        )?;
        let rows = query.query_map([], |row| {
            Ok(Folder {
                path: row.get(0)?,
                identity: row.get(1)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn projects(&self) -> Result<Vec<ProjectSummary>, ProjectError> {
        projects(&self.conn, Some(true))
    }

    pub(crate) fn hidden_projects(&self) -> Result<Vec<ProjectSummary>, ProjectError> {
        projects(&self.conn, Some(false))
    }

    pub(crate) fn remove_project(&self, id: &str) -> Result<(), ProjectError> {
        if self.conn.execute(
            "UPDATE projects SET visibility='removed' WHERE id=?1 AND visibility!='removed'",
            [id],
        )? == 0
        {
            return Err(ProjectError::Invalid("This project is no longer listed.".into()));
        }
        Ok(())
    }

    pub(crate) fn project_paths(&self) -> Result<BTreeMap<String, ProjectPaths>, ProjectError> {
        let mut query = self.conn.prepare_cached(
            "SELECT project,path,identity,visibility='missing',missing FROM project_folders JOIN projects ON id=project
             WHERE visibility!='removed' ORDER BY project,path",
        )?;
        let mut paths = BTreeMap::<String, ProjectPaths>::new();
        let mut rows = query.query([])?;
        while let Some(row) = rows.next()? {
            let project = paths.entry(row.get(0)?).or_default();
            project.folders.push(Folder {
                path: row.get(1)?,
                identity: row.get(2)?,
            });
            project.missing = row.get(3)?;
            if row.get::<_, bool>(4)? {
                project.missing_paths.insert(row.get(1)?);
            }
        }
        Ok(paths)
    }

    pub(crate) fn update_missing_projects(
        &self,
        checked: BTreeMap<String, ProjectPaths>,
    ) -> Result<bool, ProjectError> {
        let current = self.project_paths()?;
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = false;
        let mut restored = false;
        for (id, project) in checked {
            let Some(saved) = current.get(&id).filter(|saved| saved.folders == project.folders) else {
                continue;
            };
            for path in saved.missing_paths.symmetric_difference(&project.missing_paths) {
                let missing = project.missing_paths.contains(path);
                tx.execute(
                    "UPDATE project_folders SET missing=?3 WHERE project=?1 AND path=?2",
                    params![id, path, missing],
                )?;
                restored |= !missing;
            }
            let visibility = if project.missing { "missing" } else { "visible" };
            if tx.execute(
                "UPDATE projects SET visibility=?2 WHERE id=?1 AND visibility!='removed' AND visibility!=?2",
                params![id, visibility],
            )? != 0
            {
                changed = true;
                restored |= !project.missing;
            }
        }
        if restored {
            tx.execute(
                "UPDATE threads SET project_state='pending' WHERE project_state='unavailable'",
                [],
            )?;
        }
        tx.commit()?;
        Ok(changed || restored)
    }

    pub(crate) fn agent_project_folders(&self, thread: &str) -> Result<BTreeSet<String>, ProjectError> {
        Membership::read(&self.conn, thread)?.check_agent_choice()?;
        saved_working_folders(&self.conn)
    }

    pub(crate) fn launch_project(
        &self,
        project: Option<&str>,
        path: Option<&str>,
    ) -> Result<LaunchProject, ProjectError> {
        self.resolve_project(project, path, None)
    }

    pub(crate) fn resolve_project(
        &self,
        project: Option<&str>,
        path: Option<&str>,
        owner: Option<&str>,
    ) -> Result<LaunchProject, ProjectError> {
        let mut query = self.conn.prepare_cached(
            "SELECT p.id,p.name,f.path,f.identity,p.default_instance,p.default_model,p.default_effort,
                    p.default_mode,p.default_workspace,p.archive_id IS NULL AND (p.visibility='visible' OR p.id IS ?3),
                    p.default_switches
             FROM projects p JOIN project_folders f ON p.id=f.project
             WHERE ((p.id=?1 OR (p.name=?1 AND NOT EXISTS(SELECT 1 FROM projects WHERE id=?1)))
                    AND ((?2 IS NULL AND f.main=1) OR f.path=?2)) OR (?1 IS NULL AND f.path=?2) LIMIT 2",
        )?;
        let mut rows = query.query(params![project, path, owner])?;
        let unavailable =
            || ProjectError::Invalid("Choose an existing project or one of its registered folders.".into());
        let row = rows.next()?.ok_or_else(unavailable)?;
        let available: bool = row.get(9)?;
        let start = LaunchProject {
            id: row.get(0)?,
            name: row.get(1)?,
            folder: Folder {
                path: row.get(2)?,
                identity: row.get(3)?,
            },
            defaults: read_start(row)?,
            workspace: row.get(8)?,
        };
        if rows.next()?.is_some() {
            return Err(ProjectError::Ambiguous);
        }
        if !available {
            return Err(unavailable());
        }
        if Path::new(&start.folder.path).starts_with(self.copies_directory()?) {
            return Err(ProjectError::Invalid(
                "Choose a managed copy through the project it came from.".into(),
            ));
        }
        Ok(start)
    }

    pub(crate) fn verified_project(
        &self,
        thread: &str,
        cwd: &str,
        folders: &[Folder],
    ) -> Result<Option<String>, ProjectError> {
        if folders.first().is_none_or(|folder| folder.path != cwd) {
            return Ok(None);
        }
        let Some((id, state)) = self.stored_project(thread, cwd)? else {
            return Ok(None);
        };
        if let Some(matches) = self.copy_folder_matches(thread, folders)? {
            return Ok((state == "chosen" && matches).then_some(id));
        }
        let current = candidates(&self.conn, folders)?;
        Ok((current.contains(&id) && (state == "chosen" || current.len() == 1)).then_some(id))
    }

    pub(crate) fn stored_project(&self, thread: &str, cwd: &str) -> Result<Option<(String, String)>, ProjectError> {
        self.project_of(thread, cwd, false)
    }

    pub(crate) fn guided_project(&self, thread: &str, cwd: &str) -> Result<Option<String>, ProjectError> {
        Ok(self.project_of(thread, cwd, true)?.map(|(project, _)| project))
    }

    fn project_of(
        &self,
        thread: &str,
        cwd: &str,
        even_archived: bool,
    ) -> Result<Option<(String, String)>, ProjectError> {
        Ok(self
            .conn
            .query_row(
                "SELECT project_id,project_state FROM threads WHERE id=?1 AND cwd=?2 AND (?3 OR archived=0)
             AND project_id IS NOT NULL AND project_choices IS NULL AND project_state IN ('chosen','matched')",
                params![thread, cwd, even_archived],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn open_project(&self, folder: &Folder, project: Option<&str>) -> Result<String, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        if let Some(id) = project
            && !visible_project(&tx, id)?
        {
            return Err(ProjectError::Invalid("Choose a project in the list.".into()));
        }
        let restore = if project.is_none() {
            tx.query_row(
                "SELECT project FROM project_folders JOIN projects ON id=project
                 WHERE main AND path=?1 AND identity=?2 AND visibility!='visible'",
                params![folder.path, folder.identity],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        } else {
            None
        };
        let id = register(&tx, folder, project.or(restore.as_deref()))?;
        require_unarchived(&tx, &id)?;
        tx.execute(
            "UPDATE project_folders SET missing=0 WHERE project=?1 AND path=?2",
            params![id, folder.path],
        )?;
        tx.execute("UPDATE projects SET visibility='visible' WHERE id=?1", [&id])?;
        tx.execute(
            "UPDATE threads SET project_state='pending'
             WHERE project_state='unavailable'",
            [],
        )?;
        tx.commit()?;
        Ok(id)
    }

    pub(crate) fn move_thread_to_project(
        &self,
        thread: &str,
        destination: &PreparedProject,
        needs_handoff: bool,
        old_session: Option<&str>,
        now: i64,
    ) -> Result<(Vec<ProjectSummary>, bool), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let current = Membership::read(&tx, thread)?;
        self.check_direct_folder(std::iter::once(&destination.folder).chain(&destination.enclosing))?;
        let registered = !candidates(&tx, [&destination.folder])?.is_empty();
        let owners = candidates(&tx, std::iter::once(&destination.folder).chain(&destination.enclosing))?;
        let agent = destination.maker.is_agent();
        if let ProjectMaker::Agent { working_folders } = &destination.maker {
            current.check_agent_choice()?;
            if !registered && (!destination.created || !saved_working_folders(&tx)?.is_subset(working_folders)) {
                return Err(ProjectError::Invalid(
                    "Ask the person to open the folder as a project.".into(),
                ));
            }
            let allowed = match owners.as_slice() {
                [] => destination.created && current.cwd != destination.cwd,
                [one] => registered && current.owner.as_ref() == Some(one),
                _ => false,
            };
            if !allowed {
                return Err(ProjectError::needs_choice());
            }
        }
        let (project, choices, next_state) = if registered && owners.len() > 1 {
            (None, Some(owners.join(",")), "matched")
        } else {
            let project = register(&tx, &destination.folder, None)?;
            require_unarchived(&tx, &project)?;
            if !agent {
                tx.execute("UPDATE projects SET visibility='visible' WHERE id=?1", [&project])?;
            }
            let chosen = !agent || (current.state == "chosen" && current.owner.as_ref() == Some(&project));
            (Some(project), None, if chosen { "chosen" } else { "matched" })
        };
        let changed = current.owner != project || current.choices != choices;
        let first_project = !agent && !registered && current.owner.is_none() && current.choices.is_none();
        let reset = current.cwd != destination.cwd || (changed && !first_project);
        if reset {
            self.change_project_session(thread, &destination.cwd, needs_handoff, old_session, now)
                .map_err(ProjectError::Storage)?;
        }
        tx.execute(
            "UPDATE threads SET project_state=?2,project_id=?3,project_choices=?4,copy_id=NULL WHERE id=?1",
            params![thread, next_state, project, choices],
        )?;
        let saved = projects(&tx, Some(true))?;
        tx.commit()?;
        Ok((saved, reset))
    }

    pub(crate) fn pending_project_folders(&self, deferred: &[String]) -> Result<Vec<String>, ProjectError> {
        let mut query = self.conn.prepare_cached(
            "SELECT DISTINCT cwd FROM threads WHERE project_state IN ('opening','pending')
             AND (project_state='opening' OR EXISTS(SELECT 1 FROM projects))
             ORDER BY project_state LIMIT ?1",
        )?;
        let rows = query.query_map([64 + i64::try_from(deferred.len()).unwrap_or_default()], |r| {
            r.get::<_, String>(0)
        })?;
        let mut paths = rows.collect::<rusqlite::Result<Vec<_>>>()?;
        paths.retain(|path| !deferred.contains(path));
        paths.truncate(64);
        Ok(paths)
    }

    pub(crate) fn match_projects(&self, paths: BTreeMap<String, Option<Vec<Folder>>>) -> Result<bool, ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let mut changed = false;
        for (cwd, folders) in paths {
            let Some(folders) = folders else {
                tx.execute(
                    "UPDATE threads SET project_state='unavailable' WHERE cwd=?1 AND project_state IN ('pending','opening')",
                    [cwd],
                )?;
                continue;
            };
            let opening = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM threads WHERE cwd=?1 AND project_state='opening')",
                [&cwd],
                |r| r.get::<_, bool>(0),
            )?;
            if opening {
                let project = match folders.first().map(|f| register(&tx, f, None)).transpose() {
                    Ok(Some(id)) if visible_project(&tx, &id)? => Some(id),
                    Ok(_) => None,
                    Err(err @ ProjectError::Storage(_)) => return Err(err),
                    Err(_) => None,
                };
                tx.execute(
                    "UPDATE threads SET project_state=CASE WHEN ?1 IS NULL THEN 'pending' ELSE 'chosen' END,
                     project_id=?1 WHERE cwd=?2 AND project_state='opening'",
                    params![project, cwd],
                )?;
                changed |= project.is_some();
            }
            let matches = candidates(&tx, &folders)?;
            let (project, choices) = match matches.as_slice() {
                [] => (None, None),
                [one] => (Some(one), None),
                _ => (None, Some(matches.join(","))),
            };
            changed |= tx.execute(
                "UPDATE threads SET project_id=?1,project_choices=?2,project_state='matched'
                 WHERE cwd=?3 AND project_state='pending'
                 AND NOT EXISTS (SELECT 1 FROM projects WHERE id=threads.project_id AND archive_id IS NOT NULL)
                 AND (?1 IS NULL OR ?1 IN (SELECT id FROM projects WHERE visibility='visible'))
                 AND (project_id IS NULL OR project_id=?1
                 OR instr(',' || ?2 || ',', ',' || project_id || ',')>0)
                 AND (project_choices IS NULL OR ?2 IS NOT NULL)
                 AND (project_id IS NOT ?1 OR project_choices IS NOT ?2)",
                params![project, choices, cwd],
            )? != 0;
            tx.execute(
                "UPDATE threads SET project_state=CASE WHEN project_id IS NULL OR project_id=?2
                     THEN 'matched' ELSE 'unavailable' END WHERE cwd=?1 AND project_state='pending'",
                params![cwd, project],
            )?;
        }
        tx.commit()?;
        Ok(changed)
    }

    pub(crate) fn choose_project(
        &self,
        thread: &str,
        cwd: &str,
        folders: &[Folder],
        project: Option<&str>,
    ) -> Result<(), ProjectError> {
        let tx = self.conn.unchecked_transaction()?;
        let offered = tx.query_row(
            "SELECT project_choices FROM threads WHERE id=?1 AND cwd=?2 AND project_state IN ('matched','unavailable') AND project_choices IS NOT NULL",
            params![thread, cwd],
            |r| r.get::<_, String>(0),
        ).optional()?;
        let Some(offered) = offered else {
            return Err(ProjectError::Invalid(
                "Check the thread's current project before choosing.".into(),
            ));
        };
        if let Some(id) = project {
            let current = candidates(&tx, folders)?;
            if !visible_project(&tx, id)?
                || !offered.split(',').any(|item| item == id)
                || !current.iter().any(|item| item == id)
            {
                return Err(ProjectError::Filesystem(
                    "The folder or its projects changed. Check the choices again.".into(),
                ));
            }
        }
        tx.execute(
            "UPDATE threads SET project_id=?1, project_choices=NULL, project_state='chosen' WHERE id=?2",
            params![project, thread],
        )?;
        tx.commit()?;
        Ok(())
    }
}
