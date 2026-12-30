use super::{ChangeData, ChangeTarget, Store};
use crate::project::history::{Comparison, Scope, common_base};
use crate::project::recovery::{ReadReports, Reported};
use crate::project::{Folder, ProjectError};
use crowbar_protocol::lever::{ChangeSummary, RecoveryChoice, RecoveryEffect, RecoveryStart};
use rusqlite::{Connection, OpenFlags, OptionalExtension, params};
use std::cmp::Ordering;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

const MAX_FOLDERS: usize = 32;
const MAX_EXCLUDED: usize = 256;
const MAX_REGISTERED: usize = 4096;

impl Store {
    pub(crate) fn registered_identities(&self) -> Result<Option<Vec<String>>, ProjectError> {
        let mut query = self
            .conn
            .prepare_cached("SELECT DISTINCT identity FROM project_folders ORDER BY identity LIMIT ?1")?;
        let identities = query
            .query_map([(MAX_REGISTERED + 1) as i64], |row| row.get(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok((identities.len() <= MAX_REGISTERED).then_some(identities))
    }

    pub(crate) fn change_target(&self, thread: &str, turn: u64) -> Result<Option<ChangeTarget>, ProjectError> {
        let target = self
            .conn
            .query_row(
                "SELECT t.id, h.project_id, h.cwd, EXISTS(SELECT 1 FROM tasks WHERE child_thread=h.id) AS given,
                    h.copy_id IS NOT NULL OR EXISTS(SELECT 1 FROM shared_copy_folders WHERE thread=h.id AND cwd=h.cwd)
             FROM turns t JOIN threads h ON h.id=t.thread_id
             WHERE t.thread_id=?1 AND t.turn_number=?2 AND h.archived=0 AND h.project_id IS NOT NULL
             AND h.project_state IN ('chosen','matched','pending') AND h.project_choices IS NULL",
                params![thread, turn as i64],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, bool>(3)?,
                        r.get::<_, bool>(4)?,
                    ))
                },
            )
            .optional()?;
        let Some((id, project, cwd, given, copied)) = target else {
            return Ok(None);
        };
        let compared = given || !copied;
        let folders = if given || copied {
            self.folders_of_copy(thread)?.or_else(|| copied.then(Vec::new))
        } else {
            None
        };
        if let Some(folders) = folders {
            let scope = Scope {
                cwd,
                folders,
                excluded: BTreeSet::new(),
                excluded_identities: BTreeSet::new(),
            };
            return Ok(Some(ChangeTarget {
                id,
                project,
                scope,
                compared,
            }));
        }
        let mut roots = self.conn.prepare_cached(
            "SELECT path,identity FROM project_folders WHERE project=?1 ORDER BY main DESC,rowid LIMIT ?2",
        )?;
        let folders = roots
            .query_map(params![project, (MAX_FOLDERS + 1) as i64], |row| {
                Ok(Folder {
                    path: row.get(0)?,
                    identity: row.get(1)?,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let state = self
            .path()
            .parent()
            .ok_or_else(|| ProjectError::Storage("Missing Lever state folder.".into()))?;
        let mut nested = self.conn.prepare_cached(
            "SELECT DISTINCT f.path,f.identity FROM project_folders f
             WHERE f.path>=?1||'/' AND f.path<?1||'0' AND f.project<>?2
             AND NOT EXISTS (SELECT 1 FROM project_folders own WHERE own.project=?2 AND own.path=f.path)
             ORDER BY f.path LIMIT ?3",
        )?;
        let mut scope = Scope {
            cwd,
            folders,
            excluded: BTreeSet::from([state.to_owned()]),
            excluded_identities: BTreeSet::from([self.state_identity.0.clone()]),
        };
        if scope.folders.len() > MAX_FOLDERS {
            scope.folders.clear();
        }
        for root in &scope.folders {
            let paths = nested.query_map(params![root.path, project, (MAX_EXCLUDED + 1) as i64], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })?;
            for (index, entry) in paths.enumerate() {
                let (path, identity) = entry?;
                scope.excluded.insert(PathBuf::from(path));
                scope.excluded_identities.insert(identity);
                if index >= MAX_EXCLUDED
                    || scope.excluded.len() > MAX_EXCLUDED
                    || scope.excluded_identities.len() > MAX_EXCLUDED
                {
                    scope.folders.clear();
                    return Ok(Some(ChangeTarget {
                        id,
                        project,
                        scope,
                        compared,
                    }));
                }
            }
        }
        Ok(Some(ChangeTarget {
            id,
            project,
            scope,
            compared,
        }))
    }

    fn folders_of_copy(&self, thread: &str) -> Result<Option<Vec<Folder>>, ProjectError> {
        match self.copy_for_thread(thread) {
            Ok(copy) => Ok(copy.map(|(copy, _)| {
                vec![Folder {
                    path: copy.working.path,
                    identity: copy.working.identity,
                }]
            })),
            Err(error @ ProjectError::Storage(_)) => Err(error),
            Err(_) => Ok(Some(Vec::new())),
        }
    }

    pub(crate) fn begin_recovery_point(&self, target: &ChangeTarget) -> Result<String, ProjectError> {
        let point = crate::sys::random_hex(12);
        self.conn.execute(
            "INSERT INTO recovery_points(turn_id,project,point) VALUES (?1,?2,?3)
             ON CONFLICT(turn_id) DO UPDATE SET project=excluded.project,point=excluded.point",
            params![target.id, target.project, point],
        )?;
        Ok(point)
    }

    /// The recovery points whose turns are still there.
    pub(crate) fn recovery_points(&self) -> Result<BTreeSet<String>, ProjectError> {
        let mut query = self.conn.prepare_cached(
            "SELECT point FROM recovery_points UNION ALL
             SELECT id FROM project_copies WHERE json_extract(setup,'$') IS NOT 'removed'",
        )?;
        let points = query.query_map([], |row| row.get(0))?;
        Ok(points.collect::<rusqlite::Result<_>>()?)
    }

    pub(crate) fn turn_point(
        &self,
        thread: &str,
        turn: u64,
        project: &str,
    ) -> Result<Option<(i64, String)>, ProjectError> {
        Ok(self
            .conn
            .query_row(
                "SELECT t.id,p.point FROM turns t JOIN recovery_points p ON p.turn_id=t.id
             WHERE t.thread_id=?1 AND t.turn_number=?2 AND p.project=?3",
                params![thread, turn as i64, project],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?)
    }

    pub(crate) fn copy_choices(&self, project: &str, points: &[String]) -> Result<Vec<RecoveryChoice>, ProjectError> {
        if points.is_empty() {
            return Ok(Vec::new());
        }
        let mut query = self.conn.prepare_cached(
            "SELECT h.id,t.turn_number,h.title FROM json_each(?1) ids
             JOIN recovery_points r ON r.point=ids.value JOIN turns t ON t.id=r.turn_id
             JOIN threads h ON h.id=t.thread_id WHERE r.project=?2 AND h.project_id=r.project
             AND h.archived=0 AND h.project_choices IS NULL AND h.project_state IN ('chosen','matched','pending')
             ORDER BY ids.key",
        )?;
        let choices = query.query_map(params![serde_json::json!(points).to_string(), project], |row| {
            Ok(RecoveryChoice {
                point: RecoveryStart {
                    thread: row.get(0)?,
                    turn: row.get::<_, i64>(1)? as u64,
                },
                title: row.get(2)?,
            })
        })?;
        Ok(choices.collect::<rusqlite::Result<_>>()?)
    }

    /// Reads who reported edits during a turn and after it on a connection of
    /// its own, so that a long history holds up nothing else.
    pub(crate) fn turn_reports(&self, turn: i64) -> ReadReports {
        let database = self.path().to_owned();
        Arc::new(move |later| {
            let conn = Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            conn.busy_timeout(Duration::from_secs(1))?;
            let tx = conn.unchecked_transaction()?;
            Ok(reported_edits(&tx, turn, later)?)
        })
    }

    /// Takes a deleted thread's name off its edits. They stay for as long as
    /// another turn's recovery point needs them, so that its files are not
    /// taken for that turn's alone.
    pub(in crate::store) fn forget_recovery_thread(&self, thread: &str) -> Result<(), String> {
        let failed = |e| format!("could not forget the thread's edits: {e}");
        self.conn
            .execute("UPDATE recovery_edits SET thread_id=NULL WHERE thread_id=?1", [thread])
            .map_err(failed)?;
        self.conn
            .execute(
                "DELETE FROM recovery_edits WHERE thread_id IS NULL
                 AND NOT EXISTS (SELECT 1 FROM recovery_points WHERE turn_id<=newest_turn)",
                [],
            )
            .map_err(failed)?;
        Ok(())
    }

    pub(crate) fn begin_changes(&self, target: &ChangeTarget) -> Result<(), ProjectError> {
        self.conn.execute(
            "INSERT INTO turn_changes(turn_id,project,base) VALUES (?1,?2,?3)",
            params![
                target.id,
                target.project,
                common_base(&target.scope.folders).and_then(Path::to_str)
            ],
        )?;
        Ok(())
    }

    pub(crate) fn forget_changes(&self, target: &ChangeTarget) -> Result<(), ProjectError> {
        self.conn
            .execute("DELETE FROM turn_changes WHERE turn_id=?1", [target.id])?;
        Ok(())
    }

    pub(crate) fn save_changes(
        &self,
        target: &ChangeTarget,
        result: &Comparison,
        compared_at: i64,
    ) -> Result<ChangeSummary, ProjectError> {
        let files: Vec<_> = result.files.iter().map(|(file, _)| file).collect();
        let mut summary = ChangeSummary {
            files: files.len() as u32,
            incomplete: result.incomplete,
            with_others: 0,
        };
        let encoded = serde_json::to_string(&files)
            .map_err(|_| ProjectError::Storage("Could not encode file changes.".into()))?;
        let tx = self.conn.unchecked_transaction()?;
        if tx.execute(
            "UPDATE turn_changes SET files=?1, file_count=?2, incomplete=?3, compared_at=?6, project_unchanged=?7
                       WHERE turn_id=?4 AND project=?5 AND files IS NULL",
            params![
                encoded,
                summary.files,
                summary.incomplete,
                target.id,
                target.project,
                compared_at,
                result.project_unchanged()
            ],
        )? != 1
        {
            return Err(ProjectError::Storage("Missing or settled file comparison.".into()));
        }
        {
            let mut insert = tx.prepare_cached("INSERT INTO turn_diffs(turn_id,file,diff) VALUES (?1,?2,?3)")?;
            for (index, (_, patch)) in result.files.iter().enumerate() {
                if let Some(text) = patch {
                    insert.execute(params![target.id, index as i64, text])?;
                }
            }
        }
        let (thread, turn) = self.turn_of(target.id)?;
        summary.with_others = self
            .shared_counts(&thread, turn, turn)
            .map_err(ProjectError::Storage)?
            .remove(&turn)
            .unwrap_or_default();
        tx.commit()?;
        Ok(summary)
    }

    pub(crate) fn changes_beside(
        &self,
        target: &ChangeTarget,
    ) -> Result<Vec<(String, u64, ChangeSummary)>, ProjectError> {
        let mut query = self.conn.prepare_cached(
            "SELECT c.file_count,c.incomplete FROM turns o JOIN turn_changes c ON c.turn_id=o.id
             WHERE o.thread_id=?1 AND o.turn_number=?2 AND c.files IS NOT NULL",
        )?;
        let (thread, turn) = self.turn_of(target.id)?;
        let mut beside = Vec::new();
        for (thread, turn) in self.turns_beside(&thread, turn).map_err(ProjectError::Storage)? {
            if let Some(with_others) = self
                .shared_counts(&thread, turn, turn)
                .map_err(ProjectError::Storage)?
                .remove(&turn)
            {
                let summary = query.query_row(params![thread, turn as i64], |row| {
                    Ok(ChangeSummary {
                        files: row.get(0)?,
                        incomplete: row.get(1)?,
                        with_others,
                    })
                })?;
                beside.push((thread, turn, summary));
            }
        }
        Ok(beside)
    }

    fn turn_of(&self, id: i64) -> rusqlite::Result<(String, u64)> {
        self.conn
            .query_row("SELECT thread_id,turn_number FROM turns WHERE id=?1", [id], |row| {
                Ok((row.get(0)?, row.get::<_, i64>(1)? as u64))
            })
    }

    pub(crate) fn read_changes(
        &self,
        thread: &str,
        turn: u64,
        file: Option<u32>,
    ) -> Result<Option<ChangeData>, ProjectError> {
        let value: Option<String> = self
            .conn
            .query_row(
                "SELECT CASE WHEN ?3 IS NULL THEN c.files ELSE d.diff END
             FROM turns t JOIN threads h ON h.id=t.thread_id
             JOIN turn_changes c ON c.turn_id=t.id AND c.project=h.project_id
             LEFT JOIN turn_diffs d ON d.turn_id=c.turn_id AND d.file=?3
             WHERE t.thread_id=?1 AND t.turn_number=?2 AND h.archived=0
             AND h.project_state IN ('chosen','matched') AND h.project_choices IS NULL",
                params![thread, turn as i64, file],
                |r| r.get(0),
            )
            .optional()?
            .flatten();
        match (value, file) {
            (Some(text), None) => serde_json::from_str(&text)
                .map(|files| Some(ChangeData::Files(files)))
                .map_err(|_| ProjectError::Storage("Could not read file changes.".into())),
            (Some(text), Some(_)) => Ok(Some(ChangeData::Diff(text))),
            (None, _) => Ok(None),
        }
    }
}

/// Who reported edits, and how many acts of the turn can have changed
/// something other than files Lever compares. An edit is ordered by the newest
/// turn there was, and edits within the second a turn ended count as during it.
fn reported_edits(conn: &Connection, turn: i64, later: &BTreeSet<String>) -> rusqlite::Result<Reported> {
    let (own, number, ended): (String, i64, Option<i64>) = conn.query_row(
        "SELECT t.thread_id,t.turn_number,coalesce(c.compared_at,t.ended_at) FROM turns t
         LEFT JOIN turn_changes c ON c.turn_id=t.id WHERE t.id=?1",
        [turn],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    let mut reported = Reported::default();
    let mut acts = conn.prepare(
        "SELECT substr(title,1,120),count(*) OVER () FROM acts WHERE thread_id=?1 AND turn_number=?2
         AND kind NOT IN ('read','edit','search','think') ORDER BY seq LIMIT 8",
    )?;
    let mut rows = acts.query(params![own, number])?;
    while let Some(row) = rows.next()? {
        let title: String = row.get(0)?;
        reported.other_acts = row.get(1)?;
        reported.effects.push(RecoveryEffect {
            thread: own.clone(),
            turn: number as u64,
            task: None,
            title: title.split_whitespace().collect::<Vec<_>>().join(" "),
        });
    }
    let mut query = conn.prepare(
        "SELECT path,coalesce(thread_id,''),turn_number,first_edited_at,edited_at,p.point
         FROM recovery_edits e LEFT JOIN recovery_points p USING(turn_id)
         WHERE e.turn_id=?1 AND certain OR e.turn_id<>?1 AND newest_turn>=?1",
    )?;
    let mut rows = query.query([turn])?;
    while let Some(row) = rows.next()? {
        let (path, thread, at): (String, String, i64) = (row.get(0)?, row.get(1)?, row.get(2)?);
        let (first, last): (i64, i64) = (row.get(3)?, row.get(4)?);
        if thread == own {
            match at.cmp(&number) {
                Ordering::Less => {}
                Ordering::Equal => {
                    reported.own.insert(path);
                }
                Ordering::Greater => {
                    reported.since.entry(path).or_default().insert(thread);
                }
            }
            continue;
        }
        let started_later = row
            .get::<_, Option<String>>(5)?
            .is_some_and(|point| later.contains(&point));
        if !started_later && ended.is_none_or(|ended| first <= ended) {
            reported.during.entry(path.clone()).or_default().insert(thread.clone());
        }
        if started_later || ended.is_some_and(|ended| last >= ended) {
            reported.since.entry(path).or_default().insert(thread);
        }
    }
    Ok(reported)
}
