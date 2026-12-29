use super::Store;
use crate::store::{NoteError, NotesProject};
use crate::sys;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, MAX_PROJECT_NOTES, NoteDraft, NoteKind, NoteSource, ProjectNote,
};
use rusqlite::{Connection, OptionalExtension, params};
use std::path::{Path, PathBuf};
use unicase::UniCase;

const FULL: &str = "This project has 500 notes, which is as many as it keeps. Forget one it no longer needs first.";
const NO_PROJECT: &str = "Choose an existing project.";
const NO_PASSAGE: &str = "That source is not a message in this project. Choose another or remove it.";
const NO_FILE: &str = "Give the source's path from the project folder.";
const SAME: &str = "Another note in this project already says this. Forget one of them or change this one.";

impl From<rusqlite::Error> for NoteError {
    fn from(error: rusqlite::Error) -> Self {
        Self::Storage(error.to_string())
    }
}

pub(crate) struct NoteFilter {
    words: Vec<String>,
    kind: Option<NoteKind>,
}

fn folded(text: &str) -> String {
    UniCase::new(text).to_folded_case()
}

impl NoteFilter {
    pub(crate) fn new(search: Option<&str>, kind: Option<NoteKind>) -> Self {
        let words = folded(search.unwrap_or_default());
        Self {
            words: words.split_whitespace().map(str::to_owned).collect(),
            kind,
        }
    }

    fn accepts(&self, note: &ProjectNote) -> bool {
        if self.kind.is_some_and(|kind| kind != note.kind) {
            return false;
        }
        let place = note
            .source
            .as_deref()
            .filter(|source| !matches!(NoteSource::parse(source), Some(NoteSource::Passage(..))));
        let text = folded(&note.text);
        let place = folded(place.unwrap_or_default());
        self.words
            .iter()
            .all(|word| text.contains(word.as_str()) || place.contains(word.as_str()))
    }
}

const NOTES: &str = "SELECT n.id,n.kind,n.text,n.source,n.from_agent,n.created_at,n.updated_at,n.revision,
    n.source LIKE 'crowbar-thread://%' AND NOT EXISTS(
        SELECT 1 FROM threads t WHERE t.id=substr(n.source,18,instr(n.source,'#')-18)
         AND t.project_id=n.project AND t.project_choices IS NULL AND NOT t.archived)
    FROM project_notes n WHERE n.project=?1";

fn note(row: &rusqlite::Row<'_>) -> rusqlite::Result<ProjectNote> {
    Ok(ProjectNote {
        id: row.get(0)?,
        kind: NoteKind::parse(row.get_ref(1)?.as_str()?).unwrap_or_default(),
        text: row.get(2)?,
        source: row.get(3)?,
        from_agent: row.get(4)?,
        created: row.get(5)?,
        updated: row.get(6)?,
        revision: row.get::<_, i64>(7)? as u64,
        source_unavailable: row.get::<_, Option<bool>>(8)?.unwrap_or_default(),
    })
}

fn one(conn: &Connection, project: &str, id: &str) -> rusqlite::Result<Option<ProjectNote>> {
    conn.prepare_cached(&format!("{NOTES} AND n.id=?2"))?
        .query_row([project, id], note)
        .optional()
}

fn count(conn: &Connection, project: &str) -> rusqlite::Result<usize> {
    conn.prepare_cached("SELECT COUNT(*) FROM project_notes WHERE project=?1")?
        .query_row([project], |row| Ok(row.get::<_, i64>(0)? as usize))
}

fn check_room(conn: &Connection, project: &str) -> Result<(), NoteError> {
    if count(conn, project)? >= MAX_PROJECT_NOTES {
        return Err(NoteError::Refused(FULL));
    }
    Ok(())
}

pub(in crate::store::threads) fn has_message(
    conn: &Connection,
    project: &str,
    thread: &str,
    point: ForkPoint,
) -> rusqlite::Result<bool> {
    let steer = match point.message {
        ForkMessage::Steer(index) => Some(index),
        ForkMessage::Message | ForkMessage::Reply => None,
    };
    let reply = point.message == ForkMessage::Reply;
    conn.prepare_cached(
        "SELECT EXISTS(SELECT 1 FROM threads t JOIN live_turns r ON r.thread_id=t.id
          WHERE t.id=?1 AND t.project_id=?2 AND t.project_choices IS NULL AND NOT t.archived
            AND NOT EXISTS(SELECT 1 FROM thread_sides WHERE child=t.id AND independent=0)
            AND r.turn_number=?3 AND NOT r.import_pending AND (NOT ?5 OR trim(r.reply)<>'')
            AND (?4 IS NULL OR ?4<(SELECT COUNT(*) FROM steers s WHERE s.thread_id=t.id AND s.turn_number=?3)))",
    )?
    .query_row(params![thread, project, point.turn as i64, steer, reply], |row| {
        row.get(0)
    })
}

fn project_path(conn: &Connection, project: &str, path: &str) -> Result<String, NoteError> {
    if !Path::new(path).is_absolute() {
        return Ok(path.to_owned());
    }
    let mut query = conn.prepare_cached("SELECT path,main FROM project_folders WHERE project=?1 ORDER BY main DESC")?;
    let mut folders = query.query([project])?;
    while let Some(folder) = folders.next()? {
        let Ok(inside) = Path::new(path).strip_prefix(folder.get_ref(0)?.as_str().map_err(rusqlite::Error::from)?)
        else {
            continue;
        };
        if inside.as_os_str().is_empty() {
            break;
        }
        let main: bool = folder.get(1)?;
        return Ok(match inside.to_str().filter(|_| main) {
            Some(inside) => inside.to_owned(),
            None => path.to_owned(),
        });
    }
    Err(NoteError::Refused(NO_FILE))
}

fn placed(conn: &Connection, project: &str, mut draft: NoteDraft) -> Result<NoteDraft, NoteError> {
    match draft.source.as_deref().and_then(NoteSource::parse) {
        Some(NoteSource::Passage(thread, point)) if !has_message(conn, project, thread, point)? => {
            return Err(NoteError::Refused(NO_PASSAGE));
        }
        Some(NoteSource::File(path)) => draft.source = Some(project_path(conn, project, path)?),
        _ => {}
    }
    Ok(draft)
}

impl Store {
    pub(crate) fn notes_project(&self, selected: &str) -> Result<NotesProject, NoteError> {
        let mut query = self.conn.prepare_cached(
            "SELECT id,name,visibility='removed' FROM projects
              WHERE id=?1 OR (name=?1 AND visibility='visible' AND NOT EXISTS(SELECT 1 FROM projects WHERE id=?1))
              LIMIT 2",
        )?;
        let found = query.query_map([selected], |row| {
            Ok(NotesProject {
                id: row.get(0)?,
                name: row.get(1)?,
                removed: row.get(2)?,
            })
        })?;
        let mut found = found.collect::<rusqlite::Result<Vec<_>>>()?;
        match (found.pop(), found.is_empty()) {
            (Some(project), true) => Ok(project),
            (Some(_), false) => Err(NoteError::Refused(
                "Several projects match. Choose one by its project ID.",
            )),
            (None, _) => Err(NoteError::Refused(NO_PROJECT)),
        }
    }

    pub(crate) fn agent_notes_project(&self, caller: &str) -> rusqlite::Result<Option<Option<String>>> {
        Self::agent_notes_project_on(&self.conn, caller)
    }

    pub(in crate::store::threads) fn agent_notes_project_on(
        db: &Connection,
        caller: &str,
    ) -> rusqlite::Result<Option<Option<String>>> {
        db.prepare_cached(
            "SELECT CASE WHEN t.project_state IN ('matched','chosen') AND t.project_choices IS NULL
                             THEN nullif(t.project_id,'') END
                   FROM threads t
                  WHERE t.id=?1 AND t.archived=0
                    AND NOT EXISTS (SELECT 1 FROM tasks k WHERE k.child_thread=t.id AND k.limited_to<>'parent')
                    AND NOT EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.id AND limited_to<>'parent')
                    AND (EXISTS (SELECT 1 FROM promotions WHERE child_thread=t.id)
                         OR NOT EXISTS (SELECT 1 FROM tasks k JOIN task_groups g ON g.id=k.group_id
                                                              JOIN threads p ON p.id=g.parent_thread
                                         WHERE k.child_thread=t.id AND t.project_id IS NOT
                                               CASE WHEN p.project_state IN ('matched','chosen')
                                                     AND p.project_choices IS NULL THEN p.project_id END))",
        )?
        .query_row([caller], |row| row.get(0))
        .optional()
    }

    pub(crate) fn project_notes(&self, project: &str, filter: &NoteFilter) -> Result<Vec<ProjectNote>, NoteError> {
        let mut query = self
            .conn
            .prepare_cached(&format!("{NOTES} ORDER BY n.created_at DESC,n.sequence DESC"))?;
        let mut notes = query
            .query_map([project], note)?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        notes.retain(|note| filter.accepts(note));
        Ok(notes)
    }

    pub(crate) fn count_notes(&self, project: &str) -> Result<usize, NoteError> {
        Ok(count(&self.conn, project)?)
    }

    pub(crate) fn check_new_note(&self, project: &str, draft: NoteDraft) -> Result<(NoteDraft, bool), NoteError> {
        let draft = placed(&self.conn, project, draft)?;
        let kept = self.same_note(project, &draft)?.is_some();
        if !kept {
            check_room(&self.conn, project)?;
        }
        Ok((draft, kept))
    }

    fn same_note(&self, project: &str, draft: &NoteDraft) -> Result<Option<ProjectNote>, NoteError> {
        Ok(self
            .conn
            .prepare_cached(&format!("{NOTES} AND n.kind=?2 AND n.text=?3 AND n.source IS ?4"))?
            .query_row(params![project, draft.kind.as_str(), draft.text, draft.source], note)
            .optional()?)
    }

    pub(crate) fn note_file(&self, project: &str, path: &str) -> rusqlite::Result<PathBuf> {
        self.conn
            .prepare_cached("SELECT path FROM project_folders WHERE project=?1 AND main")?
            .query_row([project], |row| Ok(Path::new(row.get_ref(0)?.as_str()?).join(path)))
    }

    pub(crate) fn add_note(
        &self,
        project: &str,
        draft: NoteDraft,
        from_agent: bool,
        now: i64,
    ) -> Result<ProjectNote, NoteError> {
        let tx = self.conn.unchecked_transaction()?;
        let draft = placed(&tx, project, draft)?;
        if let Some(note) = self.same_note(project, &draft)? {
            return Ok(note);
        }
        check_room(&tx, project)?;
        let id = format!("n-{}", sys::random_hex(12));
        tx.execute(
            "INSERT INTO project_notes(id,project,kind,text,source,from_agent,created_at,updated_at,revision)
             VALUES(?1,?2,?3,?4,?5,?6,?7,?7,1)",
            params![
                id,
                project,
                draft.kind.as_str(),
                draft.text,
                draft.source,
                from_agent,
                now
            ],
        )?;
        let saved = one(&tx, project, &id)?;
        tx.commit()?;
        saved.ok_or(NoteError::Changed(None))
    }

    pub(crate) fn correct_note(
        &self,
        project: &str,
        id: &str,
        expected: Option<u64>,
        draft: NoteDraft,
        now: i64,
    ) -> Result<ProjectNote, NoteError> {
        let tx = self.conn.unchecked_transaction()?;
        let current = one(&tx, project, id)?.ok_or(NoteError::Changed(None))?;
        if expected != Some(current.revision) {
            return Err(NoteError::Changed(Some(Box::new(current))));
        }
        let draft = if current.source == draft.source {
            draft
        } else {
            placed(&tx, project, draft)?
        };
        if let Some(same) = self.same_note(project, &draft)? {
            return if same.id == id {
                Ok(same)
            } else {
                Err(NoteError::Refused(SAME))
            };
        }
        Self::clear_note_plans(&tx, id)?;
        tx.execute(
            "UPDATE project_notes SET kind=?3,text=?4,source=?5,updated_at=?6,revision=revision+1
              WHERE project=?1 AND id=?2",
            params![project, id, draft.kind.as_str(), draft.text, draft.source, now],
        )?;
        let saved = one(&tx, project, id)?;
        tx.commit()?;
        saved.ok_or(NoteError::Changed(None))
    }

    pub(crate) fn forget_note(&self, project: &str, id: &str, expected: u64) -> Result<(), NoteError> {
        let tx = self.conn.unchecked_transaction()?;
        let current = one(&tx, project, id)?.ok_or(NoteError::Changed(None))?;
        if current.revision != expected {
            return Err(NoteError::Changed(Some(Box::new(current))));
        }
        Self::clear_note_plans(&tx, id)?;
        tx.execute("DELETE FROM project_notes WHERE project=?1 AND id=?2", [project, id])?;
        tx.commit()?;
        Ok(())
    }
}
