//! Which files the threads that work together changed, may change, or cannot
//! account for.

use super::super::Store;
use super::super::records::WorkFiles;
use crate::project::Folder;
use crate::project::history::common_base;
use crowbar_protocol::lever::{ChangedFile, OverlapEvidence};
use rusqlite::{OptionalExtension, Row, params};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_EDITS: i64 = 512;
const MAX_LISTED: usize = 64;

fn failed(e: rusqlite::Error) -> String {
    format!("could not check which threads change the same files: {e}")
}

struct Writer {
    turn: i64,
    working: bool,
    start: i64,
    task: Option<String>,
    expected: Vec<String>,
}

impl Writer {
    const COLUMNS: &str = "w.id,w.state='working',w.created_at,t.id,t.files";
    const TASK: &str = "LEFT JOIN tasks t ON t.child_thread=w.thread_id AND t.child_turn=w.turn_number
                        AND EXISTS (SELECT 1 FROM task_groups k WHERE k.id=t.group_id AND k.kind='work')";

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            turn: row.get(0)?,
            working: row.get(1)?,
            start: row.get(2)?,
            task: row.get(3)?,
            expected: listed(row.get(4)?),
        })
    }
}

struct Compared {
    id: i64,
    number: u64,
    start: i64,
    end: i64,
    project: String,
    files: BTreeSet<String>,
}

fn changed_paths(files: Option<String>) -> impl Iterator<Item = String> {
    files
        .and_then(|files| serde_json::from_str::<Vec<ChangedFile>>(&files).ok())
        .unwrap_or_default()
        .into_iter()
        .map(|file| file.path)
}

fn listed(files: Option<String>) -> Vec<String> {
    files
        .and_then(|files| serde_json::from_str(&files).ok())
        .unwrap_or_default()
}

/// The name of the more specific of two paths when one holds the other.
fn meeting<'a>(one: &'a str, other: &'a str) -> Option<&'a str> {
    if Path::new(one).starts_with(other) {
        Some(one)
    } else if Path::new(other).starts_with(one) {
        Some(other)
    } else {
        None
    }
}

impl Store {
    /// The parent, Side threads and children doing work that share a folder
    /// with a thread and can change its files.
    pub(in crate::store) fn related_threads(&self, thread: &str) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached(
                "WITH parents(id) AS (
                     SELECT ?1 UNION SELECT parent FROM thread_sides WHERE child=?1
                     UNION SELECT g.parent_thread FROM tasks t JOIN task_groups g ON g.id=t.group_id
                           WHERE t.child_thread=?1 AND g.kind='work')
                 SELECT id FROM (
                     SELECT id FROM parents
                     UNION SELECT s.child FROM parents p JOIN thread_sides s ON s.parent=p.id
                     UNION SELECT t.child_thread FROM parents p JOIN task_groups g ON g.parent_thread=p.id
                           JOIN tasks t ON t.group_id=g.id WHERE g.kind='work' AND t.child_thread IS NOT NULL)
                 WHERE id<>?1",
            )?
            .query_map([thread], |row| row.get(0))?
            .collect()
    }

    /// The thread's folder, and the folder its file comparisons name files
    /// from.
    fn file_names_from(&self, thread: &str) -> Result<(PathBuf, PathBuf), String> {
        let (cwd, project): (String, Option<String>) = self
            .conn
            .query_row(
                "SELECT cwd,CASE WHEN project_state IN ('chosen','matched','pending') AND project_choices IS NULL
                                  AND copy_id IS NULL THEN project_id END FROM threads WHERE id=?1",
                [thread],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(failed)?;
        let folders = self
            .conn
            .prepare_cached("SELECT path,identity FROM project_folders WHERE project=?1 ORDER BY main DESC,rowid")
            .and_then(|mut q| {
                let folder = |row: &Row<'_>| {
                    Ok(Folder {
                        path: row.get(0)?,
                        identity: row.get(1)?,
                        device: None,
                    })
                };
                q.query_map([project], folder)?.collect::<rusqlite::Result<Vec<_>>>()
            })
            .map_err(failed)?;
        let base = common_base(&folders).map_or_else(|| PathBuf::from(&cwd), Path::to_owned);
        Ok((cwd.into(), base))
    }

    fn file_names(&self, thread: &str, paths: impl Iterator<Item = PathBuf>) -> Result<BTreeSet<String>, String> {
        let (cwd, base) = self.file_names_from(thread)?;
        Ok(paths
            .map(|path| crate::sys::normalize_lexical(&cwd.join(path)))
            .map(|path| path.strip_prefix(&base).map(Path::to_owned).unwrap_or(path))
            .filter_map(|path| path.to_str().filter(|path| !path.is_empty()).map(str::to_owned))
            .collect())
    }

    /// Saves the files a harness said it changed, each with when it last did.
    pub(crate) fn files_edited(&self, thread: &str, turn: u64, paths: Vec<PathBuf>, now: i64) -> Result<(), String> {
        for path in self.file_names(thread, paths.into_iter())? {
            self.conn
                .prepare_cached(
                    "INSERT INTO turn_edits(turn_id,path,edited_at)
                     SELECT id,?3,?4 FROM turns WHERE thread_id=?1 AND turn_number=?2
                       AND ((SELECT count(*) FROM turn_edits WHERE turn_id=turns.id)<?5
                            OR EXISTS (SELECT 1 FROM turn_edits WHERE turn_id=turns.id AND path=?3))
                     ON CONFLICT DO UPDATE SET edited_at=excluded.edited_at",
                )
                .and_then(|mut q| q.execute(params![thread, turn as i64, path, now, MAX_EDITS]))
                .map_err(failed)?;
        }
        Ok(())
    }

    /// Saves the files a parent expects a child to change.
    pub(in crate::store) fn expect_files(&self, parent: &str, task: &str, files: &[String]) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        let (cwd, _) = self.file_names_from(parent)?;
        let names = self.file_names(parent, files.iter().map(|file| cwd.join(file)))?;
        self.conn
            .execute(
                "UPDATE tasks SET files=?1 WHERE id=?2",
                params![serde_json::json!(names).to_string(), task],
            )
            .map(|_| ())
            .map_err(failed)
    }

    pub(crate) fn work_files(&self, child: &str, turn: u64) -> Result<WorkFiles, String> {
        let (expected, compared, incomplete, edited): (Option<String>, Option<String>, Option<bool>, String) = self
            .conn
            .query_row(
                "SELECT t.files,c.files,c.incomplete,
                        (SELECT json_group_array(path) FROM (SELECT path FROM turn_edits WHERE turn_id=w.id ORDER BY path))
                 FROM turns w JOIN tasks t ON t.child_thread=w.thread_id AND t.child_turn=w.turn_number
                 LEFT JOIN turn_changes c ON c.turn_id=w.id AND c.files IS NOT NULL
                 WHERE w.thread_id=?1 AND w.turn_number=?2 ORDER BY t.rowid DESC LIMIT 1",
                params![child, turn as i64],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .map_err(failed)?;
        let mut reported = listed(Some(edited));
        let known: BTreeSet<_> = reported.iter().cloned().collect();
        let mut unattributed: Vec<_> = changed_paths(compared).filter(|path| !known.contains(path)).collect();
        let omitted = reported.len().saturating_sub(MAX_LISTED) + unattributed.len().saturating_sub(MAX_LISTED);
        reported.truncate(MAX_LISTED);
        unattributed.truncate(MAX_LISTED);
        Ok(WorkFiles {
            expected: listed(expected),
            reported,
            unattributed,
            comparison: match incomplete {
                Some(false) => "complete",
                Some(true) => "partial",
                None => "unavailable",
            },
            omitted,
        })
    }

    /// Works out again which files a turn shares with the turns of related
    /// threads that worked at the same time. The children whose overlaps
    /// changed, each with its assigned turn.
    pub(crate) fn note_overlaps(&self, thread: &str, turn: u64, now: i64) -> Result<Vec<(String, u64)>, String> {
        let related = self.related_threads(thread).map_err(failed)?;
        if related.is_empty() {
            return Ok(Vec::new());
        }
        let own = self
            .conn
            .prepare_cached(&format!(
                "SELECT {} FROM turns w {} WHERE w.thread_id=?1 AND w.turn_number=?2",
                Writer::COLUMNS,
                Writer::TASK
            ))
            .and_then(|mut q| q.query_row(params![thread, turn as i64], Writer::read).optional())
            .map_err(failed)?;
        let Some(own) = own else { return Ok(Vec::new()) };
        let others: Vec<Writer> = self
            .conn
            .prepare_cached(&format!(
                "WITH ends(turn,at) AS (
                     SELECT w.id,max(coalesce(w.ended_at,?3),
                                     coalesce((SELECT max(edited_at) FROM turn_edits WHERE turn_id=w.id),0))
                     FROM turns w WHERE w.id=?1 OR w.thread_id IN (SELECT value FROM json_each(?2)))
                 SELECT {} FROM turns w JOIN ends e ON e.turn=w.id JOIN turns own ON own.id=?1
                 JOIN ends mine ON mine.turn=own.id {}
                 WHERE w.id<>own.id AND w.created_at<=mine.at AND own.created_at<=e.at
                   AND NOT EXISTS (SELECT 1 FROM tasks a JOIN task_groups b ON b.id=a.group_id
                     WHERE (a.child_thread=own.thread_id AND a.child_turn=own.turn_number
                            AND b.parent_thread=w.thread_id AND w.turn_number>=b.return_turn)
                        OR (a.child_thread=w.thread_id AND a.child_turn=w.turn_number
                            AND b.parent_thread=own.thread_id AND own.turn_number>=b.return_turn))",
                Writer::COLUMNS,
                Writer::TASK
            ))
            .and_then(|mut q| {
                q.query_map(
                    params![own.turn, serde_json::json!(related).to_string(), now],
                    Writer::read,
                )?
                .collect()
            })
            .map_err(failed)?;
        let mut changed = BTreeSet::new();
        for other in &others {
            if own.task.is_none() && other.task.is_none() {
                continue;
            }
            let files = self.files_in_common(&own, other)?;
            for (task, with) in [(&own, other), (other, &own)] {
                if let Some(id) = &task.task
                    && self.replace_overlaps(id, with.turn, &files)?
                {
                    changed.insert(id.clone());
                }
            }
        }
        changed
            .into_iter()
            .map(|task| {
                self.conn
                    .query_row("SELECT child_thread,child_turn FROM tasks WHERE id=?1", [task], |row| {
                        Ok((row.get(0)?, row.get::<_, i64>(1)? as u64))
                    })
                    .map_err(failed)
            })
            .collect()
    }

    fn edits_since(&self, writer: &Writer, start: i64) -> Result<BTreeSet<String>, String> {
        self.conn
            .prepare_cached("SELECT path FROM turn_edits WHERE turn_id=?1 AND edited_at>=?2")
            .and_then(|mut q| q.query_map(params![writer.turn, start], |row| row.get(0))?.collect())
            .map_err(failed)
    }

    fn files_in_common(&self, own: &Writer, other: &Writer) -> Result<BTreeMap<String, OverlapEvidence>, String> {
        let edited = self.edits_since(own, other.start)?;
        let theirs = self.edits_since(other, own.start)?;
        let mut common = BTreeMap::new();
        if own.working && other.working {
            let expected = |files: &[String], others: &mut dyn Iterator<Item = &String>| {
                others
                    .flat_map(|other| files.iter().filter_map(|file| meeting(file, other)))
                    .map(str::to_owned)
                    .collect::<Vec<_>>()
            };
            common.extend(
                expected(&own.expected, &mut other.expected.iter().chain(&theirs))
                    .into_iter()
                    .chain(expected(&other.expected, &mut edited.iter()))
                    .map(|file| (file, OverlapEvidence::Expected)),
            );
        }
        let reported = |file: &String| edited.contains(file) || theirs.contains(file);
        let unattributed = self
            .compared_with(own, other)?
            .into_iter()
            .filter(|file| !reported(file));
        common.extend(unattributed.map(|file| (file, OverlapEvidence::Unattributed)));
        common.extend(
            edited
                .intersection(&theirs)
                .map(|file| (file.clone(), OverlapEvidence::Reported)),
        );
        Ok(common)
    }

    /// The files that the comparisons of two turns in one project both hold.
    fn compared_with(&self, own: &Writer, other: &Writer) -> Result<BTreeSet<String>, String> {
        let both = self
            .compared("w.id IN (?1,?2)", [own.turn, other.turn])
            .map_err(failed)?;
        Ok(match both.as_slice() {
            [own, other] if own.project == other.project => own.files.intersection(&other.files).cloned().collect(),
            _ => BTreeSet::new(),
        })
    }

    fn compared(&self, which: &str, params: impl rusqlite::Params) -> rusqlite::Result<Vec<Compared>> {
        self.conn
            .prepare_cached(&format!(
                "SELECT w.id,w.turn_number,w.created_at,w.ended_at,c.project,c.files FROM turns w
                 JOIN turn_changes c ON c.turn_id=w.id AND c.files IS NOT NULL
                 WHERE w.ended_at IS NOT NULL AND {which}"
            ))?
            .query_map(params, |row| {
                Ok(Compared {
                    id: row.get(0)?,
                    number: row.get::<_, i64>(1)? as u64,
                    start: row.get(2)?,
                    end: row.get(3)?,
                    project: row.get(4)?,
                    files: changed_paths(row.get(5)?).collect(),
                })
            })?
            .collect()
    }

    /// How many files of each comparison a related thread may have changed
    /// instead, for the turns from `first` to `last` where any did.
    pub(in crate::store) fn shared_counts(
        &self,
        thread: &str,
        first: u64,
        last: u64,
    ) -> rusqlite::Result<HashMap<u64, u32>> {
        let related = self.related_threads(thread)?;
        if related.is_empty() {
            return Ok(HashMap::new());
        }
        let range = [first, last].map(|turn| i64::try_from(turn).unwrap_or(i64::MAX));
        let own = self.compared(
            "w.thread_id=?1 AND w.turn_number BETWEEN ?2 AND ?3",
            params![thread, range[0], range[1]],
        )?;
        let (Some(start), Some(end)) = (own.iter().map(|w| w.start).min(), own.iter().map(|w| w.end).max()) else {
            return Ok(HashMap::new());
        };
        let others = self.compared(
            "w.thread_id IN (SELECT value FROM json_each(?1)) AND w.created_at<=?3 AND w.ended_at>=?2",
            params![serde_json::json!(related).to_string(), start, end],
        )?;
        let mut edits = self
            .conn
            .prepare_cached("SELECT path FROM turn_edits WHERE turn_id=?1")?;
        let mut reported =
            |turn: i64| -> rusqlite::Result<HashSet<String>> { edits.query_map([turn], |row| row.get(0))?.collect() };
        let mut counts = HashMap::new();
        for own in &own {
            let mine = reported(own.id)?;
            let mut shared = HashSet::new();
            for other in &others {
                if other.project != own.project || other.start > own.end || own.start > other.end {
                    continue;
                }
                let theirs = reported(other.id)?;
                let common = own.files.intersection(&other.files);
                shared.extend(common.filter(|file| !mine.contains(*file) || theirs.contains(*file)));
            }
            if !shared.is_empty() {
                counts.insert(own.number, shared.len() as u32);
            }
        }
        Ok(counts)
    }

    fn replace_overlaps(
        &self,
        task: &str,
        turn: i64,
        files: &BTreeMap<String, OverlapEvidence>,
    ) -> Result<bool, String> {
        let word = |evidence: &OverlapEvidence| serde_json::json!(evidence).as_str().unwrap_or_default().to_owned();
        let files: BTreeMap<String, String> = files
            .iter()
            .map(|(file, evidence)| (file.clone(), word(evidence)))
            .collect();
        let saved: BTreeMap<String, String> = self
            .conn
            .prepare_cached("SELECT path,evidence FROM work_overlaps WHERE task=?1 AND turn_id=?2")
            .and_then(|mut q| {
                q.query_map(params![task, turn], |row| Ok((row.get(0)?, row.get(1)?)))?
                    .collect()
            })
            .map_err(failed)?;
        if saved == files {
            return Ok(false);
        }
        self.all_or_none("save which files two threads share", || {
            self.conn
                .execute(
                    "DELETE FROM work_overlaps WHERE task=?1 AND turn_id=?2",
                    params![task, turn],
                )
                .map_err(failed)?;
            let mut insert = self
                .conn
                .prepare_cached("INSERT INTO work_overlaps(task,turn_id,path,evidence) VALUES (?1,?2,?3,?4)")
                .map_err(failed)?;
            for (path, evidence) in &files {
                insert.execute(params![task, turn, path, evidence]).map_err(failed)?;
            }
            Ok(true)
        })
    }
}
