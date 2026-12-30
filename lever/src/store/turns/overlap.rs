//! Which files the threads that work together changed, may change, or cannot
//! account for. Every file is kept by its full path, since threads name files
//! from different folders.

use super::super::Store;
use super::super::records::{SelectedTurn, SelectedTurns, TaskFiles, shown_path};
use crate::project::ThreadAtWork;
use crowbar_protocol::lever::{ChangedFile, OverlapEvidence, RecoveryScope, TaskChanges, TaskOverlap, TaskSummary};
use rusqlite::{OptionalExtension, Row, params};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_EDITS: i64 = 512;
const MAX_LISTED: usize = 64;

const FURTHER_UP: &str = "UNION SELECT s.parent FROM above a CROSS JOIN thread_sides s ON s.child=a.id
    UNION SELECT g.parent_thread FROM above a CROSS JOIN tasks t ON t.child_thread=a.id
          CROSS JOIN task_groups g ON g.id=t.group_id WHERE t.limited_to='parent'";

fn related() -> String {
    format!(
        "WITH RECURSIVE above(id) AS (SELECT ?1 {FURTHER_UP}), branch(id) AS (
             SELECT id FROM above
             UNION SELECT s.child FROM branch b CROSS JOIN thread_sides s ON s.parent=b.id
             UNION SELECT t.child_thread FROM branch b CROSS JOIN task_groups g ON g.parent_thread=b.id
                   CROSS JOIN tasks t ON t.group_id=g.id WHERE t.limited_to='parent' AND t.child_thread IS NOT NULL)
         SELECT id FROM branch WHERE id<>?1"
    )
}

const ASSIGNMENT: &str = "w.thread_id=?1 AND w.turn_number>=(SELECT coalesce(c.continues,c.turn_number) FROM turns c
        WHERE c.thread_id=?1 AND c.turn_number=?2)
    AND f.turn_number=(SELECT coalesce(c.continues,c.turn_number) FROM turns c WHERE c.thread_id=?1 AND c.turn_number=?2)";

fn began(thread: &str, turn: &str) -> String {
    format!(
        "(SELECT coalesce(a.continues,a.turn_number) FROM turns a WHERE a.thread_id={thread} AND a.turn_number<={turn}
             AND a.origin IS NOT 'harness' ORDER BY a.turn_number DESC LIMIT 1)"
    )
}

fn edits_under_assignment() -> String {
    format!(
        "WITH RECURSIVE below(id,until) AS (
             SELECT ?1,NULL
             UNION SELECT t.child_thread,CASE WHEN b.until IS NOT NULL
                       OR EXISTS (SELECT 1 FROM promotions p WHERE p.child_thread=t.child_thread) THEN {} END
                   FROM below b CROSS JOIN task_groups g ON g.parent_thread=b.id CROSS JOIN tasks t ON t.group_id=g.id
                   WHERE t.child_thread IS NOT NULL AND (b.until IS NULL OR {}<=b.until))
         SELECT e.path FROM below b CROSS JOIN turns w ON w.thread_id=b.id CROSS JOIN turn_edits e ON e.turn_id=w.id
         WHERE (b.until IS NULL OR {}<=b.until)
           AND e.newest_turn>=coalesce((SELECT f.id FROM turns c JOIN turns f ON f.thread_id=c.thread_id
               AND f.turn_number=coalesce(c.continues,c.turn_number) WHERE c.thread_id=?1 AND c.turn_number=?2),0)",
        began("t.child_thread", "t.child_turn"),
        began("g.parent_thread", "g.parent_turn"),
        began("w.thread_id", "w.turn_number"),
    )
}

const GIVEN_UNDER: &str = "WITH RECURSIVE below(id) AS (
        SELECT ?1
        UNION SELECT t.id FROM below b CROSS JOIN task_groups g ON g.within_task=b.id CROSS JOIN tasks t ON t.group_id=g.id)
    SELECT t.child_thread,t.child_turn FROM below b CROSS JOIN tasks t ON t.id=b.id
    WHERE t.id<>?1 AND t.limited_to='parent' AND t.child_thread IS NOT NULL ORDER BY t.rowid";

fn failed(e: rusqlite::Error) -> String {
    format!("could not check which threads change the same files: {e}")
}

struct Assigned {
    first: i64,
    turn: u64,
}

#[derive(serde::Deserialize)]
struct ReportedIn {
    turn: u64,
    asked: bool,
}

/// A turn that can change files, and the work it was given.
struct Writer {
    id: i64,
    thread: String,
    turn: u64,
    working: bool,
    start: i64,
    /// When it last did anything, or none while it works.
    end: Option<i64>,
    task: Option<String>,
    assigned: Option<Assigned>,
    expected: Vec<String>,
    above: Vec<String>,
    reported_to: HashMap<String, ReportedIn>,
}

impl Writer {
    const END: &str = "CASE WHEN w.ended_at IS NOT NULL THEN
        max(w.ended_at,coalesce((SELECT max(edited_at) FROM turn_edits WHERE turn_id=w.id),0)) END";

    fn columns() -> String {
        let end = Self::END;
        format!(
            "w.id,w.thread_id,w.turn_number,w.state='working',w.created_at,{end},t.id,t.files,f.id,t.child_turn,
             (WITH RECURSIVE within(task) AS (
                  SELECT t.id
                  UNION SELECT r.within_task FROM within n CROSS JOIN tasks o ON o.id=n.task
                        CROSS JOIN task_groups r ON r.id=o.group_id WHERE r.within_task IS NOT NULL)
              SELECT json_group_object(r.parent_thread,json_object('turn',COALESCE(o.read_turn,o.return_turn),
                         'asked',json(iif(o.read_turn IS NULL,'false','true'))))
              FROM within n CROSS JOIN tasks o ON o.id=n.task CROSS JOIN task_groups r ON r.id=o.group_id
              WHERE COALESCE(o.read_turn,o.return_turn) IS NOT NULL AND (o.id=t.id OR {end}<=o.ended_at)),
             (WITH RECURSIVE above(id) AS (SELECT w.thread_id {FURTHER_UP})
              SELECT json_group_array(id) FROM above WHERE id<>w.thread_id)"
        )
    }

    const FROM: &str = "turns w
        LEFT JOIN turns a ON a.id=(SELECT s.id FROM turns s WHERE s.thread_id=w.thread_id
            AND s.turn_number<=w.turn_number AND s.origin IS NOT 'harness' ORDER BY s.turn_number DESC LIMIT 1)
        LEFT JOIN turns f ON f.thread_id=a.thread_id AND f.turn_number=coalesce(a.continues,a.turn_number)
        LEFT JOIN tasks t ON t.child_thread=f.thread_id AND t.limited_to='parent'
            AND f.turn_number=(SELECT coalesce(c.continues,c.turn_number) FROM turns c
                WHERE c.thread_id=t.child_thread AND c.turn_number=t.child_turn)";

    fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            id: row.get(0)?,
            thread: row.get(1)?,
            turn: row.get::<_, i64>(2)? as u64,
            working: row.get(3)?,
            start: row.get(4)?,
            end: row.get(5)?,
            task: row.get(6)?,
            expected: row
                .get::<_, Option<String>>(7)?
                .and_then(|files| serde_json::from_str(&files).ok())
                .unwrap_or_default(),
            assigned: match (row.get(6)?, row.get(8)?) {
                (Some::<String>(_), Some(first)) => Some(Assigned {
                    first,
                    turn: row.get::<_, i64>(9)? as u64,
                }),
                _ => None,
            },
            reported_to: serde_json::from_str(&row.get::<_, String>(10)?).unwrap_or_default(),
            above: serde_json::from_str(&row.get::<_, String>(11)?).unwrap_or_default(),
        })
    }

    fn first_turn(&self) -> i64 {
        self.assigned.as_ref().map_or(self.id, |assigned| assigned.first)
    }

    fn assignment(&self) -> Option<(String, u64)> {
        Some((self.thread.clone(), self.assigned.as_ref()?.turn))
    }

    fn is_above(&self, other: &Self) -> bool {
        other.above.contains(&self.thread)
    }

    fn passed_on(&self, below: &Self, file: &str) -> bool {
        self.is_above(below) && below.expected.iter().any(|given| Path::new(file).starts_with(given))
    }

    fn follows(&self, below: &Self) -> bool {
        below
            .reported_to
            .get(&self.thread)
            .is_some_and(|reported| self.turn >= reported.turn)
    }

    fn at_once(&self, other: &Self) -> bool {
        self.end.is_none_or(|end| other.start <= end) && other.end.is_none_or(|end| self.start <= end)
    }

    /// Whether two turns worked at the same time, neither of them on the
    /// other's results.
    fn beside(&self, other: &Self) -> bool {
        self.at_once(other) && !self.follows(other) && !other.follows(self)
    }

    fn explains(&self, other: &Self) -> bool {
        let reported = other.reported_to.get(&self.thread);
        let asked = reported.is_some_and(|reported| reported.asked && reported.turn == self.turn);
        self.at_once(other) && (asked || !self.follows(other))
    }
}

#[derive(Default)]
pub(crate) struct SavedEdits {
    pub(crate) new_file: bool,
    pub(crate) newer_edit: bool,
}

struct TouchedFiles {
    expected: Vec<String>,
    reported: BTreeSet<String>,
    unattributed: BTreeSet<String>,
    comparison: &'static str,
    compared_at: Option<i64>,
}

impl TouchedFiles {
    fn join(&mut self, below: Self) {
        self.reported.extend(below.reported);
        self.unattributed.extend(below.unattributed);
        self.unattributed.retain(|file| !self.reported.contains(file));
        if self.comparison != below.comparison {
            self.comparison = "partial";
        }
    }

    fn shown_from(&self, folder: &Path) -> TaskFiles {
        let show = |path: &String| shown_path(Path::new(path), folder);
        let mut reported: Vec<_> = self.reported.iter().map(show).collect();
        let mut unattributed: Vec<_> = self.unattributed.iter().map(show).collect();
        let omitted = reported.len().saturating_sub(MAX_LISTED) + unattributed.len().saturating_sub(MAX_LISTED);
        reported.truncate(MAX_LISTED);
        unattributed.truncate(MAX_LISTED);
        TaskFiles {
            expected: self.expected.iter().map(show).collect(),
            reported,
            unattributed,
            comparison: self.comparison,
            omitted,
        }
    }
}

/// A turn that ended and what its comparison holds.
struct Compared {
    writer: Writer,
    project: String,
    incomplete: bool,
    at: i64,
    files: BTreeSet<String>,
}

pub(crate) fn full_path(folder: &Path, path: &Path) -> Option<String> {
    let path = crate::sys::normalize_lexical(&folder.join(path));
    path.to_str().map(str::to_owned)
}

/// The more specific of two paths when one holds the other.
pub(crate) fn meeting<'a>(one: &'a str, other: &'a str) -> Option<&'a str> {
    if Path::new(one).starts_with(other) {
        Some(one)
    } else if Path::new(other).starts_with(one) {
        Some(other)
    } else {
        None
    }
}

impl Store {
    /// Every other thread of the work a thread belongs to: the threads above
    /// it, and all their Side threads and children doing work.
    fn related_threads(&self, thread: &str) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached(&related())?
            .query_map([thread], |row| row.get(0))?
            .collect()
    }

    fn working_folder(&self, thread: &str) -> Result<PathBuf, String> {
        self.conn
            .query_row("SELECT cwd FROM threads WHERE id=?1", [thread], |row| {
                row.get::<_, String>(0).map(PathBuf::from)
            })
            .map_err(failed)
    }

    /// Saves the files a harness said it changed, each with the newest turn
    /// that had begun by then, which orders edits and turns within a second.
    pub(crate) fn files_edited(
        &self,
        thread: &str,
        turn: u64,
        paths: &[PathBuf],
        now: i64,
    ) -> Result<SavedEdits, String> {
        let folder = self.working_folder(thread)?;
        self.real_files_edited(thread, turn, &folder, paths, now)?;
        let mut saved = SavedEdits::default();
        for path in paths.iter().filter_map(|path| full_path(&folder, path)) {
            let newest = || {
                self.conn
                    .prepare_cached(
                        "SELECT (SELECT max(newest_turn) FROM turn_edits WHERE turn_id=t.id AND path=?3) FROM turns t
                         WHERE t.thread_id=?1 AND t.turn_number=?2",
                    )
                    .and_then(|mut q| {
                        q.query_row(params![thread, turn as i64, path], |row| row.get::<_, Option<i64>>(0))
                    })
                    .optional()
                    .map_err(failed)
            };
            let before = newest()?;
            self.conn
                .prepare_cached(
                    "INSERT INTO turn_edits(turn_id,path,newest_turn,first_edited_at,edited_at)
                     SELECT id,?3,(SELECT max(id) FROM turns),?4,?4 FROM turns WHERE thread_id=?1 AND turn_number=?2
                       AND ((SELECT count(DISTINCT path) FROM turn_edits WHERE turn_id=turns.id)<?5
                            OR EXISTS (SELECT 1 FROM turn_edits WHERE turn_id=turns.id AND path=?3))
                     ON CONFLICT DO UPDATE SET edited_at=excluded.edited_at",
                )
                .and_then(|mut q| q.execute(params![thread, turn as i64, path, now, MAX_EDITS]))
                .map_err(failed)?;
            let after = newest()?;
            saved.new_file |= before == Some(None) && after != before;
            saved.newer_edit |= after != before;
        }
        Ok(saved)
    }

    /// Saves which files were changed for recovery, by the path each one really
    /// had then, since a link can lead elsewhere by the time someone asks.
    fn real_files_edited(
        &self,
        thread: &str,
        turn: u64,
        folder: &Path,
        paths: &[PathBuf],
        now: i64,
    ) -> Result<(), String> {
        let mut save = self
            .conn
            .prepare_cached(
                "INSERT INTO recovery_edits
                 SELECT id,thread_id,turn_number,?3,?5,(SELECT max(id) FROM turns),?4,?4 FROM turns
                 WHERE thread_id=?1 AND turn_number=?2
                 ON CONFLICT DO UPDATE SET edited_at=excluded.edited_at",
            )
            .map_err(failed)?;
        let paths = paths
            .iter()
            .map(|path| folder.join(path.components().as_path()))
            .collect();
        for (path, certain) in crate::sys::real_edits(paths) {
            if let Some(path) = path.to_str() {
                save.execute(params![thread, turn as i64, path, now, certain])
                    .map_err(failed)?;
            }
        }
        Ok(())
    }

    fn copied_folder(&self, task: &str, given_from: &Path) -> Result<Option<(PathBuf, PathBuf)>, String> {
        let Some((source, copy)) = self
            .conn
            .query_row(
                "SELECT copy->>'$.copy_source',copy->>'$.copy_path' FROM tasks
                 WHERE id=?1 AND copy->>'$.copy_path' IS NOT NULL",
                [task],
                |row| Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?)),
            )
            .optional()
            .map_err(failed)?
        else {
            return Ok(None);
        };
        let read = self.root_that_was_copied(source, &given_from.to_string_lossy())?;
        Ok(Some((read.into(), copy.into())))
    }

    pub(crate) fn root_that_was_copied(&self, source: String, given_from: &str) -> Result<String, String> {
        let given_in = self.copy_in_path(given_from).map_err(|e| e.message().to_owned())?;
        Ok(given_in.map_or(source, |(copy, _)| copy.working.path))
    }

    /// Saves the files a parent expects a child to change.
    pub(in crate::store) fn expect_files(&self, parent: &str, task: &str, files: &[String]) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        let folder = self.working_folder(parent)?;
        let copied = self.copied_folder(task, &folder)?;
        let files: BTreeSet<_> = files
            .iter()
            .filter_map(|file| full_path(&folder, Path::new(file)))
            .filter_map(|file| match &copied {
                Some((read, copy)) => match Path::new(&file).strip_prefix(read) {
                    Ok(inside) => full_path(copy, inside),
                    Err(_) => Some(file),
                },
                None => Some(file),
            })
            .collect();
        self.conn
            .execute(
                "UPDATE tasks SET files=?1 WHERE id=?2",
                params![serde_json::json!(files).to_string(), task],
            )
            .map(|_| ())
            .map_err(failed)
    }

    fn writers(&self, which: &str, params: impl rusqlite::Params) -> Result<Vec<Writer>, String> {
        self.conn
            .prepare_cached(&format!(
                "SELECT {} FROM {} WHERE {which}",
                Writer::columns(),
                Writer::FROM
            ))
            .and_then(|mut q| q.query_map(params, Writer::read)?.collect())
            .map_err(failed)
    }

    fn task_turns(&self, child: &str, turn: u64) -> Result<Vec<Writer>, String> {
        self.writers(
            &format!("{ASSIGNMENT} ORDER BY w.turn_number"),
            params![child, turn as i64],
        )
    }

    pub(crate) fn recovery_turns(
        &self,
        thread: &str,
        turn: u64,
        scope: &RecoveryScope,
    ) -> Result<SelectedTurns, crate::project::ProjectError> {
        let limit = crate::project::recovery::MAX_POINTS + 1;
        let mut result = SelectedTurns::default();
        let (selection, key) = match scope {
            RecoveryScope::Turn | RecoveryScope::Change { .. } => {
                result.turns.push(SelectedTurn {
                    thread: thread.to_owned(),
                    turn,
                    task: None,
                });
                return Ok(result);
            }
            RecoveryScope::Thread => {
                result.turns = self
                    .conn
                    .prepare_cached(
                        "SELECT turn_number FROM turns WHERE thread_id=?1 ORDER BY turn_number DESC LIMIT ?2",
                    )?
                    .query_map(params![thread, limit], |row| {
                        Ok(SelectedTurn {
                            thread: thread.to_owned(),
                            turn: row.get::<_, i64>(0)? as u64,
                            task: None,
                        })
                    })?
                    .collect::<rusqlite::Result<_>>()?;
                return Ok(result);
            }
            RecoveryScope::Task { task } => ("t.id", task),
            RecoveryScope::Group { group } => ("g.id", group),
        };
        let first = began("w.thread_id", "w.turn_number");
        let query = format!(
            "SELECT w.thread_id,w.turn_number,t.id FROM task_groups g JOIN tasks t ON t.group_id=g.id
             JOIN threads owner ON owner.id=g.parent_thread
             LEFT JOIN threads child ON child.id=t.child_thread AND child.project_id=owner.project_id
             LEFT JOIN turns c ON c.thread_id=child.id AND c.turn_number=t.child_turn
             LEFT JOIN turns w ON w.thread_id=c.thread_id AND w.turn_number>=coalesce(c.continues,c.turn_number)
                AND {first}=coalesce(c.continues,c.turn_number)
             WHERE g.parent_thread=?1 AND {selection}=?2 AND NOT owner.archived
             AND owner.project_choices IS NULL AND owner.project_state IN ('chosen','matched')
             AND (t.child_thread IS NOT NULL OR (t.state NOT IN ('starting','refused')
                 AND t.deleted_prompt_may_have_been_sent IS NOT 0
                 AND NOT EXISTS (SELECT 1 FROM waiting_tasks WHERE task=t.id)))
             ORDER BY w.id DESC LIMIT ?3"
        );
        let mut statement = self.conn.prepare_cached(&query)?;
        let mut rows = statement.query(params![thread, key, limit])?;
        while let Some(row) = rows.next()? {
            if let Some(thread) = row.get(0)? {
                result.turns.push(SelectedTurn {
                    thread,
                    turn: row.get::<_, i64>(1)? as u64,
                    task: row.get(2)?,
                });
            } else {
                result.incomplete = true;
            }
        }
        Ok(result)
    }

    fn task_comparisons(&self, child: &str, turn: u64) -> Result<Vec<Compared>, String> {
        self.compared(ASSIGNMENT, params![child, turn as i64]).map_err(failed)
    }

    fn unattributed(&self, turns: &[Writer], compared: &[Compared]) -> Result<BTreeSet<String>, String> {
        let Some(first) = turns.first() else {
            return Ok(BTreeSet::new());
        };
        let ids = |turns: &[Writer]| turns.iter().map(|turn| turn.id).collect::<Vec<_>>();
        let explained = self.edits_since(&ids(turns), 0)?;
        if compared.iter().all(|compared| compared.files.is_subset(&explained)) {
            return Ok(BTreeSet::new());
        }
        let mut others = self.writers_at_once(&first.thread, turns)?;
        others.retain(|other| turns.iter().any(|turn| other.explains(turn)));
        let tasks: HashSet<_> = others.iter().filter_map(Writer::assignment).collect();
        let threads: BTreeSet<_> = tasks.iter().map(|(thread, _)| thread).collect();
        let mut later = self.writers(
            "w.origin='harness' AND w.thread_id IN (SELECT value FROM json_each(?1))",
            [serde_json::json!(threads).to_string()],
        )?;
        later.retain(|turn| turn.assignment().is_some_and(|task| tasks.contains(&task)));
        others.append(&mut later);
        let others = ids(&others);
        let mut unattributed = BTreeSet::new();
        for compared in compared {
            let theirs = self.edits_between(&others, compared.writer.id, Some(compared.at))?;
            let files = compared.files.difference(&explained);
            unattributed.extend(files.filter(|file| !theirs.contains(*file)).cloned());
        }
        Ok(unattributed)
    }

    fn touched_files(&self, child: &str, turn: u64) -> Result<TouchedFiles, String> {
        let turns = self.task_turns(child, turn)?;
        let first = turns.first().ok_or("The child's turn is gone.")?;
        let reported = self.edits_since(&turns.iter().map(|turn| turn.id).collect::<Vec<_>>(), 0)?;
        let compared = self.task_comparisons(child, turn)?;
        let comparison = if compared.is_empty() {
            "unavailable"
        } else if compared.len() < turns.len() || compared.iter().any(|compared| compared.incomplete) {
            "partial"
        } else {
            "complete"
        };
        Ok(TouchedFiles {
            expected: first.expected.clone(),
            reported,
            unattributed: self.unattributed(&turns, &compared)?,
            comparison,
            compared_at: compared.iter().map(|compared| compared.at).max(),
        })
    }

    pub(crate) fn edited_its_folder_since(&self, thread: &str, turn: u64) -> Result<bool, String> {
        let mut folders = vec![self.working_folder(thread)?];
        folders.extend(self.folder_beside_copy(thread)?.map(PathBuf::from));
        let inside = |path: &String| folders.iter().any(|folder| Path::new(path).starts_with(folder));
        self.conn
            .prepare_cached(&edits_under_assignment())
            .and_then(|mut q| {
                q.query_map(params![thread, turn as i64], |row| row.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()
            })
            .map(|paths| paths.iter().any(inside))
            .map_err(failed)
    }

    fn task_folder(&self, child: &str, turn: u64) -> Result<PathBuf, String> {
        self.conn
            .prepare_cached(
                "SELECT coalesce((SELECT coalesce(copy->>'$.copy_path',cwd) FROM tasks
                     WHERE child_thread=?1 AND child_turn=?2),cwd)
                 FROM threads WHERE id=?1",
            )
            .and_then(|mut q| q.query_row(params![child, turn as i64], |row| row.get::<_, String>(0)))
            .map(PathBuf::from)
            .map_err(failed)
    }

    /// Threads with work under way, in the order that work began, and the files
    /// it has changed or was given to change.
    pub(crate) fn at_work(&self, threads: &BTreeSet<&String>) -> Result<Vec<ThreadAtWork>, String> {
        let mut found = Vec::new();
        for thread in threads {
            let writers = self.writers(
                "w.thread_id=?1 AND (w.state='working'
                    OR EXISTS (SELECT 1 FROM subagents s WHERE s.thread_id=w.thread_id
                        AND s.turn_number=w.turn_number AND (s.state='working' OR EXISTS
                            (SELECT 1 FROM subagent_acts a WHERE a.subagent_id=s.id AND a.state='background')))
                    OR EXISTS (SELECT 1 FROM acts a WHERE a.thread_id=w.thread_id
                        AND a.turn_number=w.turn_number AND a.state='background'))
                 ORDER BY w.id",
                [thread],
            )?;
            let mut files = BTreeSet::new();
            for writer in &writers {
                files.extend(self.edits_beside(writer, writer)?);
                files.extend(writer.expected.iter().cloned());
            }
            let row = self
                .conn
                .query_row("SELECT title,cwd,mode FROM threads WHERE id=?1", [thread], |row| {
                    Ok(ThreadAtWork {
                        title: row.get(0)?,
                        cwd: row.get(1)?,
                        mode: row.get(2)?,
                        thread: (*thread).clone(),
                        files,
                    })
                })
                .map_err(failed)?;
            found.push((writers.first().map(|writer| writer.id), row));
        }
        found.sort_by_key(|(began, _)| *began);
        Ok(found.into_iter().map(|(_, thread)| thread).collect())
    }

    /// What is known of the files a child changed, named from its folder.
    pub(crate) fn task_files(&self, child: &str, turn: u64) -> Result<TaskFiles, String> {
        let folder = self.task_folder(child, turn)?;
        Ok(self.touched_files(child, turn)?.shown_from(&folder))
    }

    pub(crate) fn files_of_whole_task(&self, task: &str, child: &str, turn: u64) -> Result<TaskFiles, String> {
        let folder = self.task_folder(child, turn)?;
        let mut files = self.touched_files(child, turn)?;
        let below: Vec<(String, i64)> = self
            .conn
            .prepare_cached(GIVEN_UNDER)
            .and_then(|mut q| q.query_map([task], |row| Ok((row.get(0)?, row.get(1)?)))?.collect())
            .map_err(failed)?;
        for (thread, turn) in below {
            files.join(self.touched_files(&thread, turn as u64)?);
        }
        Ok(files.shown_from(&folder))
    }

    pub(in crate::store) fn add_file_changes(&self, task: &mut TaskSummary) -> Result<(), String> {
        let Some(child) = task.child.as_ref().filter(|_| !task.access.limited()) else {
            return Ok(());
        };
        let folder = self.task_folder(&child.thread, child.turn)?;
        let files = self.touched_files(&child.thread, child.turn)?;
        let told: HashSet<&String> = task
            .overlaps
            .iter()
            .filter(|overlap| overlap.evidence != OverlapEvidence::Expected)
            .flat_map(|overlap| &overlap.files)
            .collect();
        let named = |files: BTreeSet<String>| {
            let mut files: Vec<_> = files
                .iter()
                .map(|file| shown_path(Path::new(file), &folder))
                .filter(|file| !told.contains(file))
                .collect();
            files.sort();
            let count = files.len() as u32;
            files.truncate(TaskOverlap::NAMED);
            (files, count)
        };
        let (reported, reported_count) = named(files.reported);
        let (unattributed, unattributed_count) = named(files.unattributed);
        let copy = task.copy.as_ref().and_then(|copy| copy.made.as_ref());
        let alone = match copy.filter(|_| unattributed_count > 0) {
            Some(copy) => self.alone_in(&copy.copy_path, &child.thread, files.compared_at)?,
            None => false,
        };
        task.changes = (reported_count + unattributed_count > 0).then(|| {
            Box::new(TaskChanges {
                reported,
                reported_count,
                unattributed,
                unattributed_count,
                alone,
            })
        });
        Ok(())
    }

    fn alone_in(&self, copy: &str, child: &str, until: Option<i64>) -> Result<bool, String> {
        self.conn
            .prepare_cached(
                "SELECT NOT EXISTS(SELECT 1 FROM threads WHERE id<>?1 AND created_at<=coalesce(?3,created_at)
                     AND (cwd=?2 OR (cwd>=?2||'/' AND cwd<?2||'0')))",
            )
            .and_then(|mut q| q.query_row(params![child, copy, until], |row| row.get(0)))
            .map_err(failed)
    }

    fn writers_at_once(&self, thread: &str, own: &[Writer]) -> Result<Vec<Writer>, String> {
        let related = self.related_threads(thread).map_err(failed)?;
        let start = own.iter().map(|own| own.start).min();
        if related.is_empty() || start.is_none() {
            return Ok(Vec::new());
        }
        let end = own
            .iter()
            .map(|own| own.end)
            .collect::<Option<Vec<_>>>()
            .and_then(|ends| ends.into_iter().max());
        let mut others = self.writers(
            "w.thread_id IN (SELECT value FROM json_each(?1)) AND (?2 IS NULL OR w.created_at<=?2)
             AND (w.ended_at IS NULL OR w.ended_at>=?3
                  OR EXISTS (SELECT 1 FROM turn_edits e WHERE e.turn_id=w.id AND e.edited_at>=?3))",
            params![serde_json::json!(related).to_string(), end, start],
        )?;
        others.retain(|other| own.iter().any(|own| own.at_once(other)));
        Ok(others)
    }

    /// Works out again which files a turn shares with the turns of related
    /// threads that worked at the same time. The children whose overlaps
    /// changed, each with its assigned turn.
    pub(crate) fn note_overlaps(&self, thread: &str, turn: u64) -> Result<Vec<(String, u64)>, String> {
        let own = self.writers("w.thread_id=?1 AND w.turn_number=?2", params![thread, turn as i64])?;
        let mut changed = BTreeSet::new();
        for other in self.writers_at_once(thread, &own)? {
            for own in own.iter().filter(|own| own.beside(&other)) {
                for (writer, with) in [(own, &other), (&other, own)] {
                    if let (Some(task), Some(assigned)) = (&writer.task, &writer.assigned)
                        && self.replace_overlaps(task, with.id, &self.shared_by_task(writer, assigned, with)?)?
                    {
                        changed.insert((writer.thread.clone(), assigned.turn));
                    }
                }
            }
        }
        for (child, turn) in self.tasks_beside(thread, turn)? {
            if self.forget_explained(&child, turn)? {
                changed.insert((child, turn));
            }
        }
        Ok(changed.into_iter().collect())
    }

    fn shared_by_task(
        &self,
        writer: &Writer,
        assigned: &Assigned,
        with: &Writer,
    ) -> Result<BTreeMap<String, OverlapEvidence>, String> {
        let turns = self.task_turns(&writer.thread, assigned.turn)?;
        let mut common = BTreeMap::new();
        for turn in turns.iter().filter(|turn| turn.beside(with)) {
            for (file, evidence) in self.files_in_common(turn, with)? {
                common
                    .entry(file)
                    .and_modify(|known: &mut OverlapEvidence| *known = evidence.min(*known))
                    .or_insert(evidence);
            }
        }
        if common
            .values()
            .any(|evidence| *evidence == OverlapEvidence::Unattributed)
        {
            let compared = self.task_comparisons(&writer.thread, assigned.turn)?;
            let unattributed = self.unattributed(&turns, &compared)?;
            common.retain(|file, evidence| *evidence != OverlapEvidence::Unattributed || unattributed.contains(file));
        }
        Ok(common)
    }

    fn forget_explained(&self, child: &str, turn: u64) -> Result<bool, String> {
        let turns = self.task_turns(child, turn)?;
        let Some(task) = turns.first().and_then(|turn| turn.task.as_ref()) else {
            return Ok(false);
        };
        let doubted = self
            .conn
            .prepare_cached("SELECT 1 FROM work_overlaps WHERE task=?1 AND evidence='unattributed'")
            .and_then(|mut q| q.exists([task]))
            .map_err(failed)?;
        if !doubted {
            return Ok(false);
        }
        let unattributed = self.unattributed(&turns, &self.task_comparisons(child, turn)?)?;
        self.conn
            .execute(
                "DELETE FROM work_overlaps WHERE task=?1 AND evidence='unattributed'
                   AND path NOT IN (SELECT value FROM json_each(?2))",
                params![task, serde_json::json!(unattributed).to_string()],
            )
            .map(|forgotten| forgotten > 0)
            .map_err(failed)
    }

    pub(crate) fn tasks_beside(&self, thread: &str, turn: u64) -> Result<Vec<(String, u64)>, String> {
        let mut own = self.writers("w.thread_id=?1 AND w.turn_number=?2", params![thread, turn as i64])?;
        if let Some(assigned) = own.first().and_then(|own| own.assigned.as_ref()) {
            own = self.task_turns(thread, assigned.turn)?;
        }
        let mut others = self.writers_at_once(thread, &own)?;
        others.retain(|other| own.iter().any(|own| own.explains(other)));
        let tasks: BTreeSet<_> = own.iter().chain(&others).filter_map(Writer::assignment).collect();
        Ok(tasks.into_iter().collect())
    }

    fn edits_since(&self, turns: &[i64], newest_turn: i64) -> Result<BTreeSet<String>, String> {
        self.edits_between(turns, newest_turn, None)
    }

    fn edits_between(&self, turns: &[i64], newest_turn: i64, until: Option<i64>) -> Result<BTreeSet<String>, String> {
        let turns = serde_json::json!(turns).to_string();
        self.conn
            .prepare_cached(
                "SELECT path FROM turn_edits WHERE turn_id IN (SELECT value FROM json_each(?1)) AND newest_turn>=?2
                   AND (?3 IS NULL OR first_edited_at<=?3)",
            )
            .and_then(|mut q| {
                q.query_map(params![turns, newest_turn, until], |row| row.get(0))?
                    .collect()
            })
            .map_err(failed)
    }

    /// The files a turn's harness changed, without what a thread above
    /// changed before the other turn's work began.
    fn edits_beside(&self, writer: &Writer, other: &Writer) -> Result<BTreeSet<String>, String> {
        self.edits_since(
            &[writer.id],
            if writer.is_above(other) { other.first_turn() } else { 0 },
        )
    }

    fn files_in_common(&self, own: &Writer, other: &Writer) -> Result<BTreeMap<String, OverlapEvidence>, String> {
        let edited = self.edits_beside(own, other)?;
        let theirs = self.edits_beside(other, own)?;
        let mut common = BTreeMap::new();
        if own.working && other.working {
            let passed_on = own.is_above(other) || other.is_above(own);
            let given = other.expected.iter().filter(|_| !passed_on);
            let changed = theirs.iter().filter(|file| !own.passed_on(other, file));
            let against_ours = own
                .expected
                .iter()
                .flat_map(|file| given.clone().chain(changed.clone()).map(move |theirs| (file, theirs)));
            let against_theirs = edited
                .iter()
                .filter(|file| !other.passed_on(own, file))
                .flat_map(|file| other.expected.iter().map(move |theirs| (file, theirs)));
            common.extend(
                against_ours
                    .chain(against_theirs)
                    .filter_map(|(file, theirs)| meeting(file, theirs))
                    .map(|file| (file.to_owned(), OverlapEvidence::Expected)),
            );
        }
        common.extend(
            self.compared_with(own, other)?
                .into_iter()
                .map(|file| (file, OverlapEvidence::Unattributed)),
        );
        common.extend(
            edited
                .intersection(&theirs)
                .map(|file| (file.clone(), OverlapEvidence::Reported)),
        );
        Ok(common)
    }

    /// The files that the comparisons of two turns in one project both hold.
    fn compared_with(&self, own: &Writer, other: &Writer) -> Result<BTreeSet<String>, String> {
        let both = self.compared("w.id IN (?1,?2)", [own.id, other.id]).map_err(failed)?;
        Ok(match both.as_slice() {
            [own, other] if own.project == other.project => own.files.intersection(&other.files).cloned().collect(),
            _ => BTreeSet::new(),
        })
    }

    fn compared(&self, which: &str, params: impl rusqlite::Params) -> rusqlite::Result<Vec<Compared>> {
        let mut query = self.conn.prepare_cached(&format!(
            "SELECT {},c.project,c.incomplete,c.files,c.base,c.compared_at FROM {} JOIN turn_changes c ON c.turn_id=w.id
             WHERE c.files IS NOT NULL AND w.ended_at IS NOT NULL AND {which}",
            Writer::columns(),
            Writer::FROM
        ))?;
        let mut rows = query.query(params)?;
        let mut compared = Vec::new();
        while let Some(row) = rows.next()? {
            let project: String = row.get(12)?;
            let base: Option<String> = row.get(15)?;
            let files: Vec<ChangedFile> = serde_json::from_str(&row.get::<_, String>(14)?).unwrap_or_default();
            compared.push(Compared {
                writer: Writer::read(row)?,
                incomplete: row.get(13)?,
                at: row.get(16)?,
                files: files
                    .iter()
                    .filter_map(|file| full_path(Path::new(base.as_deref()?), Path::new(&file.path)))
                    .collect(),
                project,
            });
        }
        Ok(compared)
    }

    /// The turns whose comparisons a turn's own comparison can change the
    /// count of.
    pub(in crate::store) fn turns_beside(&self, thread: &str, turn: u64) -> Result<Vec<(String, u64)>, String> {
        let own = self.writers("w.thread_id=?1 AND w.turn_number=?2", params![thread, turn as i64])?;
        let Some(own) = own.first() else {
            return Ok(Vec::new());
        };
        let related = serde_json::json!(self.related_threads(thread).map_err(failed)?).to_string();
        let others = self.writers(
            "w.thread_id IN (SELECT value FROM json_each(?1)) AND w.ended_at IS NOT NULL
             AND (?2 IS NULL OR w.created_at<=?2)",
            params![related, own.end],
        )?;
        Ok(others
            .into_iter()
            .filter(|other| own.beside(other))
            .map(|other| (other.thread, other.turn))
            .collect())
    }

    /// How many files of each comparison a related thread may have changed
    /// instead, for the turns from `first` to `last` where any did.
    pub(in crate::store) fn shared_counts(
        &self,
        thread: &str,
        first: u64,
        last: u64,
    ) -> Result<HashMap<u64, u32>, String> {
        let related = self.related_threads(thread).map_err(failed)?;
        if related.is_empty() {
            return Ok(HashMap::new());
        }
        let range = [first, last].map(|turn| i64::try_from(turn).unwrap_or(i64::MAX));
        let own = self
            .compared(
                "w.thread_id=?1 AND w.turn_number BETWEEN ?2 AND ?3",
                params![thread, range[0], range[1]],
            )
            .map_err(failed)?;
        if own.is_empty() {
            return Ok(HashMap::new());
        }
        let related = serde_json::json!(related).to_string();
        let start = own.iter().map(|own| own.writer.start).min();
        let end = own.iter().filter_map(|own| own.writer.end).max();
        let others = self
            .compared(
                "w.thread_id IN (SELECT value FROM json_each(?1)) AND w.created_at<=?3
             AND max(w.ended_at,coalesce((SELECT max(edited_at) FROM turn_edits WHERE turn_id=w.id),0))>=?2",
                params![related, start, end],
            )
            .map_err(failed)?;
        let mut counts = HashMap::new();
        for own in &own {
            let mut shared = HashSet::new();
            for other in &others {
                if other.project != own.project || !own.writer.beside(&other.writer) {
                    continue;
                }
                let mine = self.edits_beside(&own.writer, &other.writer)?;
                let theirs = self.edits_beside(&other.writer, &own.writer)?;
                let common = own.files.intersection(&other.files);
                shared.extend(common.filter(|file| !mine.contains(*file) || theirs.contains(*file)));
            }
            if !shared.is_empty() {
                counts.insert(own.writer.turn, shared.len() as u32);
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finding_related_threads_never_reads_every_task_or_side() {
        let dir = std::env::temp_dir().join(format!("crowbar-related-{}", crate::sys::random_hex(6)));
        std::fs::create_dir(&dir).unwrap();
        let store = Store::open(&dir.join("lever.db"), 1).unwrap();
        let mut plan = store
            .conn
            .prepare(&format!("EXPLAIN QUERY PLAN {}", related()))
            .unwrap();
        let steps: Vec<String> = plan
            .query_map(["t"], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for step in &steps {
            let reads = step.starts_with("SCAN s ") || step.starts_with("SCAN t ") || step.starts_with("SCAN g ");
            assert!(!reads && !step.contains("child_thread>?"), "{steps:#?}");
        }
        drop(plan);
        store.close().unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
