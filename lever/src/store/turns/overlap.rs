//! Which files the threads that work together changed, may change, or cannot
//! account for. Every file is kept by its full path, since threads name files
//! from different folders.

use super::super::Store;
use super::super::records::{WorkFiles, shown_path};
use crate::project::history::common_base;
use crate::project::{Folder, ThreadAtWork};
use crowbar_protocol::lever::{ChangedFile, OverlapEvidence};
use rusqlite::{Row, params};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

const MAX_EDITS: i64 = 512;
const MAX_LISTED: usize = 64;

const RELATED: &str = "WITH parents(id) AS (
        SELECT ?1 UNION SELECT parent FROM thread_sides WHERE child=?1
        UNION SELECT g.parent_thread FROM tasks t JOIN task_groups g ON g.id=t.group_id
              WHERE t.child_thread=?1 AND g.kind='work')
    SELECT id FROM (
        SELECT id FROM parents
        UNION SELECT s.child FROM parents p CROSS JOIN thread_sides s ON s.parent=p.id
        UNION SELECT t.child_thread FROM parents p CROSS JOIN task_groups g ON g.parent_thread=p.id
              CROSS JOIN tasks t ON t.group_id=g.id WHERE g.kind='work' AND t.child_thread IS NOT NULL)
    WHERE id<>?1";

fn failed(e: rusqlite::Error) -> String {
    format!("could not check which threads change the same files: {e}")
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
    expected: Vec<String>,
    parent: Option<String>,
    /// The parent's turn that got this child's results.
    return_turn: Option<u64>,
}

impl Writer {
    const COLUMNS: &str = "w.id,w.thread_id,w.turn_number,w.state='working',w.created_at,
        CASE WHEN w.ended_at IS NOT NULL THEN
            max(w.ended_at,coalesce((SELECT max(edited_at) FROM turn_edits WHERE turn_id=w.id),0)) END,
        t.id,t.files,g.parent_thread,COALESCE(t.read_turn,t.return_turn)";
    const FROM: &str = "turns w
        LEFT JOIN tasks t ON t.child_thread=w.thread_id AND t.child_turn=w.turn_number
            AND EXISTS (SELECT 1 FROM task_groups k WHERE k.id=t.group_id AND k.kind='work')
        LEFT JOIN task_groups g ON g.id=t.group_id";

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
            parent: row.get(8)?,
            return_turn: row.get::<_, Option<i64>>(9)?.map(|turn| turn as u64),
        })
    }

    fn gave(&self, child: &Self) -> bool {
        child.parent.as_ref() == Some(&self.thread)
    }

    fn follows(&self, child: &Self) -> bool {
        self.gave(child) && child.return_turn.is_some_and(|turn| self.turn >= turn)
    }

    /// Whether two turns worked at the same time, neither of them on the
    /// other's results.
    fn beside(&self, other: &Self) -> bool {
        self.end.is_none_or(|end| other.start <= end)
            && other.end.is_none_or(|end| self.start <= end)
            && !self.follows(other)
            && !other.follows(self)
    }
}

/// A turn that ended and what its comparison holds.
struct Compared {
    writer: Writer,
    project: String,
    incomplete: bool,
    files: BTreeSet<String>,
}

fn full_path(folder: &Path, path: &Path) -> Option<String> {
    let path = crate::sys::normalize_lexical(&folder.join(path));
    path.to_str().map(str::to_owned)
}

/// The more specific of two paths when one holds the other.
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
    /// The parent, Side threads and children doing work that work beside a
    /// thread.
    fn related_threads(&self, thread: &str) -> rusqlite::Result<Vec<String>> {
        self.conn
            .prepare_cached(RELATED)?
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

    /// The folder that a project's comparisons name files from now. One made
    /// before Lever saved it with each comparison has nothing better.
    fn comparison_base(&self, project: &str) -> rusqlite::Result<PathBuf> {
        let folders = self
            .conn
            .prepare_cached("SELECT path,identity FROM project_folders WHERE project=?1 ORDER BY main DESC,rowid")?
            .query_map([project], |row| {
                Ok(Folder {
                    path: row.get(0)?,
                    identity: row.get(1)?,
                    device: None,
                })
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(common_base(&folders).map_or_default(Path::to_owned))
    }

    /// Saves the files a harness said it changed. Each keeps the newest turn
    /// that had begun by then, which orders edits and turns within a second.
    /// Whether any is new to the turn.
    pub(crate) fn files_edited(&self, thread: &str, turn: u64, paths: &[PathBuf], now: i64) -> Result<bool, String> {
        let folder = self.working_folder(thread)?;
        let known = || {
            self.conn
                .prepare_cached(
                    "SELECT count(*) FROM turn_edits e JOIN turns t ON t.id=e.turn_id
                     WHERE t.thread_id=?1 AND t.turn_number=?2",
                )
                .and_then(|mut q| q.query_row(params![thread, turn as i64], |row| row.get::<_, i64>(0)))
                .map_err(failed)
        };
        let before = known()?;
        for path in paths.iter().filter_map(|path| full_path(&folder, path)) {
            self.conn
                .prepare_cached(
                    "INSERT INTO turn_edits(turn_id,path,edited_at,newest_turn)
                     SELECT id,?3,?4,(SELECT max(id) FROM turns) FROM turns WHERE thread_id=?1 AND turn_number=?2
                       AND ((SELECT count(*) FROM turn_edits WHERE turn_id=turns.id)<?5
                            OR EXISTS (SELECT 1 FROM turn_edits WHERE turn_id=turns.id AND path=?3))
                     ON CONFLICT DO UPDATE SET edited_at=excluded.edited_at,newest_turn=excluded.newest_turn",
                )
                .and_then(|mut q| q.execute(params![thread, turn as i64, path, now, MAX_EDITS]))
                .map_err(failed)?;
        }
        Ok(known()? > before)
    }

    /// Saves the files a parent expects a child to change.
    pub(in crate::store) fn expect_files(&self, parent: &str, task: &str, files: &[String]) -> Result<(), String> {
        if files.is_empty() {
            return Ok(());
        }
        let folder = self.working_folder(parent)?;
        let files: BTreeSet<_> = files
            .iter()
            .filter_map(|file| full_path(&folder, Path::new(file)))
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
                Writer::COLUMNS,
                Writer::FROM
            ))
            .and_then(|mut q| q.query_map(params, Writer::read)?.collect())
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
                        AND s.turn_number=w.turn_number AND s.state='working')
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
                .query_row(
                    "SELECT title,cwd,coalesce(mode,'') FROM threads WHERE id=?1",
                    [thread],
                    |row| {
                        Ok(ThreadAtWork {
                            title: row.get(0)?,
                            cwd: row.get(1)?,
                            mode: row.get(2)?,
                            thread: (*thread).clone(),
                            files,
                        })
                    },
                )
                .map_err(failed)?;
            found.push((writers.first().map(|writer| writer.id), row));
        }
        found.sort_by_key(|(began, _)| *began);
        Ok(found.into_iter().map(|(_, thread)| thread).collect())
    }

    /// What is known of the files a child changed, named from its folder.
    pub(crate) fn work_files(&self, child: &str, turn: u64) -> Result<WorkFiles, String> {
        let folder = self.working_folder(child)?;
        let writer = self
            .writers("w.thread_id=?1 AND w.turn_number=?2", params![child, turn as i64])?
            .pop()
            .ok_or("The child's turn is gone.")?;
        let edited = self.edits_beside(&writer, &writer)?;
        let compared = self.compared("w.id=?1", [writer.id]).map_err(failed)?.pop();
        let show = |path: &String| shown_path(Path::new(path), &folder);
        let mut reported: Vec<_> = edited.iter().map(show).collect();
        let mut unattributed: Vec<_> = compared
            .iter()
            .flat_map(|compared| compared.files.difference(&edited))
            .map(show)
            .collect();
        let omitted = reported.len().saturating_sub(MAX_LISTED) + unattributed.len().saturating_sub(MAX_LISTED);
        reported.truncate(MAX_LISTED);
        unattributed.truncate(MAX_LISTED);
        Ok(WorkFiles {
            expected: writer.expected.iter().map(show).collect(),
            reported,
            unattributed,
            comparison: match compared {
                Some(compared) if compared.incomplete => "partial",
                Some(_) => "complete",
                None => "unavailable",
            },
            omitted,
        })
    }

    /// Works out again which files a turn shares with the turns of related
    /// threads that worked at the same time. The children whose overlaps
    /// changed, each with its assigned turn.
    pub(crate) fn note_overlaps(&self, thread: &str, turn: u64) -> Result<Vec<(String, u64)>, String> {
        let related = self.related_threads(thread).map_err(failed)?;
        if related.is_empty() {
            return Ok(Vec::new());
        }
        let own = self.writers("w.thread_id=?1 AND w.turn_number=?2", params![thread, turn as i64])?;
        let Some(own) = own.first() else {
            return Ok(Vec::new());
        };
        let others = self.writers(
            "w.thread_id IN (SELECT value FROM json_each(?1)) AND (?2 IS NULL OR w.created_at<=?2)
             AND (w.ended_at IS NULL OR w.ended_at>=?3
                  OR EXISTS (SELECT 1 FROM turn_edits e WHERE e.turn_id=w.id AND e.edited_at>=?3))",
            params![serde_json::json!(related).to_string(), own.end, own.start],
        )?;
        let mut changed = BTreeSet::new();
        for other in others.iter().filter(|other| own.beside(other)) {
            if own.task.is_none() && other.task.is_none() {
                continue;
            }
            let files = self.files_in_common(own, other)?;
            for (writer, with) in [(own, other), (other, own)] {
                if let Some(task) = &writer.task
                    && self.replace_overlaps(task, with.id, &files)?
                {
                    changed.insert((writer.thread.clone(), writer.turn));
                }
            }
        }
        Ok(changed.into_iter().collect())
    }

    /// The files a turn's harness changed, without what a parent changed
    /// before it gave the other turn its work.
    fn edits_beside(&self, writer: &Writer, other: &Writer) -> Result<BTreeSet<String>, String> {
        self.conn
            .prepare_cached("SELECT path FROM turn_edits WHERE turn_id=?1 AND newest_turn>=?2")
            .and_then(|mut q| {
                q.query_map(
                    params![writer.id, if writer.gave(other) { other.id } else { 0 }],
                    |row| row.get(0),
                )?
                .collect()
            })
            .map_err(failed)
    }

    fn files_in_common(&self, own: &Writer, other: &Writer) -> Result<BTreeMap<String, OverlapEvidence>, String> {
        let edited = self.edits_beside(own, other)?;
        let theirs = self.edits_beside(other, own)?;
        let mut common = BTreeMap::new();
        if own.working && other.working {
            let own_or_edited = own.expected.iter().chain(&edited);
            let expected = own_or_edited.flat_map(|file| other.expected.iter().map(move |theirs| (file, theirs)));
            let edits = own
                .expected
                .iter()
                .flat_map(|file| theirs.iter().map(move |theirs| (file, theirs)));
            common.extend(
                expected
                    .chain(edits)
                    .filter_map(|(file, theirs)| meeting(file, theirs))
                    .map(|file| (file.to_owned(), OverlapEvidence::Expected)),
            );
        }
        let reported = |file: &String| edited.contains(file) || theirs.contains(file);
        let compared = self.compared_with(own, other)?;
        common.extend(
            compared
                .into_iter()
                .filter(|file| !reported(file))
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
            "SELECT {},c.project,c.incomplete,c.files,c.base FROM {} JOIN turn_changes c ON c.turn_id=w.id
             WHERE c.files IS NOT NULL AND w.ended_at IS NOT NULL AND {which}",
            Writer::COLUMNS,
            Writer::FROM
        ))?;
        let mut rows = query.query(params)?;
        let mut compared = Vec::new();
        while let Some(row) = rows.next()? {
            let project: String = row.get(10)?;
            let base = match row.get::<_, Option<String>>(13)? {
                Some(base) => base.into(),
                None => self.comparison_base(&project)?,
            };
            let files: Vec<ChangedFile> = serde_json::from_str(&row.get::<_, String>(12)?).unwrap_or_default();
            compared.push(Compared {
                writer: Writer::read(row)?,
                incomplete: row.get(11)?,
                files: files
                    .iter()
                    .filter_map(|file| full_path(&base, Path::new(&file.path)))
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
        let mut plan = store.conn.prepare(&format!("EXPLAIN QUERY PLAN {RELATED}")).unwrap();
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
