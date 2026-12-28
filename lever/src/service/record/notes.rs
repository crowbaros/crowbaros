use super::super::wire::unix_now;
use super::{Recorded, Recorder};
use crate::mcp::notes::NoteSearch;
use crate::store::{NoteError, NoteFilter, NotesProject};
use crowbar_protocol::lever::{
    FindNotes, ForgetNote, FoundNotes, KeepNote, NoteDraft, NoteKind, NoteSource, ProjectNote,
};
use serde::Serialize;

const MAX_FOUND_BYTES: usize = 64 * 1024;
const NO_PROJECT: &str = "This thread has no project, so it has no notes.";
const NOT_FOR_THREAD: &str = "This thread cannot look up project notes.";
const UNREAD: &str = "Could not read the project's notes.";
const REMOVED: &str = "Bring this project back before adding or correcting its notes.";
const NO_NEW_NOTES: &str = "The person removed this project, so it takes no new notes.";
const NO_SUCH_FILE: &str = "There is no such file in this project. Give another source or leave it out.";

#[derive(Serialize)]
struct AgentNote {
    kind: NoteKind,
    text: String,
    date: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    corrected: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    source: Option<String>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    source_unavailable: bool,
}

#[derive(Serialize)]
struct AgentNotes {
    notes: Vec<AgentNote>,
    matches: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    next_cursor: Option<String>,
}

fn date(at: i64) -> String {
    let (year, month, day) = crate::sys::civil_from_days(at.div_euclid(86_400));
    format!("{year:04}-{month:02}-{day:02}")
}

fn passage(source: Option<&str>) -> Option<&str> {
    match source.and_then(NoteSource::parse) {
        Some(NoteSource::Passage(thread, _)) => Some(thread),
        _ => None,
    }
}

impl Recorded<'_> {
    fn seen_by_person(&self, mut note: ProjectNote) -> ProjectNote {
        note.source_unavailable |= passage(note.source.as_deref()).is_some_and(|thread| self.being_deleted(thread));
        note
    }

    fn seen_by_agent(&self, caller: &str, project: &str, note: ProjectNote) -> AgentNote {
        let readable = |thread: &str| {
            self.notes_project_of(thread).as_deref() == Ok(project)
                && (thread == caller || self.ordinary_thread(thread))
        };
        let source_unavailable = passage(note.source.as_deref()).is_some_and(|thread| !readable(thread));
        let (first, last) = (date(note.created), date(note.updated));
        AgentNote {
            kind: note.kind,
            text: note.text,
            corrected: (first != last).then_some(last),
            date: first,
            source: note.source.filter(|_| !source_unavailable),
            source_unavailable,
        }
    }

    pub(in crate::service) fn person_notes(&self, query: &FindNotes) -> Result<FoundNotes, NoteError> {
        let project = self.store.notes_project(&query.project)?;
        let filter = NoteFilter::new(query.search.as_deref(), query.kind);
        let notes = self.store.project_notes(&project.id, &filter)?;
        Ok(FoundNotes {
            total: self.store.count_notes(&project.id)?,
            notes: notes.into_iter().map(|note| self.seen_by_person(note)).collect(),
            project: project.id,
            name: project.name,
            search: query.search.clone(),
            kind: query.kind,
        })
    }

    pub(in crate::service) fn notes_project_of(&self, caller: &str) -> Result<String, String> {
        if self.being_deleted(caller) || self.holds_old_session(caller) {
            return Err(NOT_FOR_THREAD.into());
        }
        let project = self.store.agent_notes_project(caller).map_err(|_| UNREAD)?;
        project.ok_or(NOT_FOR_THREAD)?.ok_or_else(|| NO_PROJECT.into())
    }

    pub(in crate::service) fn person_gave_work(&self, child: &str) -> bool {
        matches!(self.task_for_child(child), Ok(Some((parent, task)))
            if !task.access.limited() && self.may_ask_the_person(&parent, task.turn))
    }

    pub(in crate::service) fn may_suggest_note(&self, thread: &str, turn: u64) -> bool {
        self.may_ask_the_person(thread, turn)
            || matches!(self.task_parent(thread), Ok(Some(_)))
                && self.turns.working_turn(thread).is_some_and(|active| {
                    active.turn == turn && active.stop_asked.is_none() && (active.from_person || active.given_by_person)
                })
    }

    pub(in crate::service) fn suggested_note(
        &self,
        caller: &str,
        project: &str,
        draft: NoteDraft,
    ) -> Result<(NoteDraft, bool), NoteError> {
        if self.store.notes_project(project)?.removed {
            return Err(NoteError::Refused(NO_NEW_NOTES));
        }
        if passage(draft.source.as_deref())
            .is_some_and(|thread| thread != caller && self.agent_history_access(caller, thread).is_none())
        {
            return Err(NoteError::Refused(
                "That source is not a message in this project you can read. Give another or leave it out.",
            ));
        }
        let (draft, kept) = self.store.check_new_note(project, draft)?;
        if let Some(NoteSource::File(path)) = draft.source.as_deref().and_then(NoteSource::parse)
            && !self.store.note_file(project, path)?.is_file()
        {
            return Err(NoteError::Refused(NO_SUCH_FILE));
        }
        Ok((draft, kept))
    }
}

fn open(project: NotesProject) -> Result<String, NoteError> {
    if project.removed {
        return Err(NoteError::Refused(REMOVED));
    }
    Ok(project.id)
}

impl Recorder<'_> {
    pub(in crate::service) fn find_notes_mcp(
        &self,
        caller: &str,
        turn: Option<u64>,
        search: &NoteSearch,
    ) -> Result<String, String> {
        let record = Recorded::new(self.store, self.journal, self.turns);
        let project = record.notes_project_of(caller)?;
        let filter = NoteFilter::new(search.search.as_deref(), search.kind);
        let found = self.store.project_notes(&project, &filter).map_err(|_| UNREAD)?;
        let first = match &search.cursor {
            None => 0,
            Some(after) => {
                let last = found.iter().position(|note| &note.id == after);
                last.ok_or("That note is gone. Search again without a cursor.")? + 1
            }
        };
        let mut page = AgentNotes {
            notes: Vec::new(),
            matches: found.len(),
            next_cursor: None,
        };
        let mut bytes = 256;
        let mut last = None;
        let mut sources = Vec::new();
        for note in found.into_iter().skip(first) {
            let id = note.id.clone();
            let revision = note.revision;
            let note = record.seen_by_agent(caller, &project, note);
            bytes += serde_json::to_string(&note).map_err(|_| UNREAD)?.len() + 1;
            if bytes > MAX_FOUND_BYTES {
                page.next_cursor = last;
                break;
            }
            sources.push((id.clone(), revision));
            page.notes.push(note);
            last = Some(id);
        }
        let text = serde_json::to_string(&page).map_err(|_| UNREAD)?;
        if let Some(turn) = turn {
            self.store
                .remember_goal_notes(caller, turn, &sources)
                .map_err(|_| UNREAD)?;
        }
        Ok(text)
    }

    pub(in crate::service) fn keep_note(&self, request: KeepNote) -> Result<(String, ProjectNote, bool), NoteError> {
        let project = open(self.store.notes_project(&request.project)?)?;
        let draft = request.draft.checked().map_err(NoteError::Refused)?;
        let (note, existing) = if let Some(id) = &request.note {
            let corrected = self
                .store
                .correct_note(&project, id, request.expected_revision, draft, unix_now())?;
            (corrected, false)
        } else {
            let (draft, existing) = self.store.check_new_note(&project, draft)?;
            let kept = self.store.add_note(&project, draft, request.from_agent, unix_now())?;
            (kept, existing)
        };
        Ok((project, note, existing))
    }

    pub(in crate::service) fn forget_note(&self, request: &ForgetNote) -> Result<String, NoteError> {
        let project = self.store.notes_project(&request.project)?.id;
        self.store
            .forget_note(&project, &request.note, request.expected_revision)?;
        Ok(project)
    }
}
