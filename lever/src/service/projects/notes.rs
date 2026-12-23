use super::super::wire::{RequestOutcome, error_outcome, notes_changed};
use super::{Service, answer};
use crate::store::NoteError;
use crowbar_protocol::lever::{ErrorCode, FindNotes, ForgetNote, KeepNote, MAX_NOTE_SEARCH_BYTES, Reply, RestoreNote};

fn refused(project: &str, error: NoteError) -> RequestOutcome {
    match error {
        NoteError::Refused(message) => error_outcome(ErrorCode::Refused, message),
        NoteError::Storage(message) => error_outcome(ErrorCode::StorageError, &message),
        NoteError::Changed(note) => answer(Reply::NoteChanged {
            project: project.to_owned(),
            note: note.map(|note| *note),
        }),
    }
}

fn saved(project: String, reply: Reply) -> RequestOutcome {
    RequestOutcome {
        broadcasts: vec![notes_changed(project)],
        ..answer(reply)
    }
}

impl Service {
    pub(in super::super) fn person_notes(&self, query: &FindNotes) -> RequestOutcome {
        if query
            .search
            .as_ref()
            .is_some_and(|words| words.len() > MAX_NOTE_SEARCH_BYTES)
        {
            return error_outcome(ErrorCode::InvalidRequest, "Shorten the search to 512 bytes.");
        }
        match self.recorded().person_notes(query) {
            Ok(found) => answer(Reply::ProjectNotes(found)),
            Err(error) => refused(&query.project, error),
        }
    }

    pub(in super::super) fn keep_note(&mut self, request: KeepNote) -> RequestOutcome {
        let selected = request.project.clone();
        match self.record().keep_note(request) {
            Ok((project, note)) => saved(project.clone(), Reply::NoteKept { project, note }),
            Err(error) => refused(&selected, error),
        }
    }

    pub(in super::super) fn forget_note(&mut self, request: &ForgetNote) -> RequestOutcome {
        match self.record().forget_note(request) {
            Ok((project, true)) => saved(project, Reply::Ok),
            Ok((_, false)) => answer(Reply::Ok),
            Err(error) => refused(&request.project, error),
        }
    }

    pub(in super::super) fn restore_note(&mut self, request: RestoreNote) -> RequestOutcome {
        let selected = request.project.clone();
        match self.record().restore_note(request) {
            Ok((project, note)) => saved(project.clone(), Reply::NoteKept { project, note }),
            Err(error) => refused(&selected, error),
        }
    }
}
