use super::super::wire::{RequestOutcome, error_outcome, notes_changed, store_failed};
use super::{Service, answer};
use crate::log::Log;
use crate::store::NoteError;
use crowbar_protocol::lever::{ErrorCode, FindNotes, ForgetNote, KeepNote, MAX_NOTE_SEARCH_BYTES, Reply};

fn refused(project: String, note: String, error: NoteError, log: &mut Log) -> RequestOutcome {
    match error {
        NoteError::Refused(message) => error_outcome(ErrorCode::Refused, message),
        NoteError::Changed(now) => answer(Reply::NoteChanged {
            project,
            note,
            now: now.map(|now| *now),
        }),
        NoteError::Storage(why) => {
            store_failed(log, &why);
            error_outcome(
                ErrorCode::StorageError,
                "Could not save or read the project's notes. Try again.",
            )
        }
    }
}

fn saved(project: String, reply: Reply) -> RequestOutcome {
    RequestOutcome {
        broadcasts: vec![notes_changed(project)],
        ..answer(reply)
    }
}

impl Service {
    pub(in super::super) fn person_notes(&self, query: FindNotes, log: &mut Log) -> RequestOutcome {
        if query
            .search
            .as_ref()
            .is_some_and(|words| words.len() > MAX_NOTE_SEARCH_BYTES)
        {
            return error_outcome(ErrorCode::InvalidRequest, "Shorten the search to 512 bytes.");
        }
        match self.recorded().person_notes(&query) {
            Ok(found) => answer(Reply::ProjectNotes(found)),
            Err(error) => refused(query.project, String::new(), error, log),
        }
    }

    pub(in super::super) fn keep_note(&mut self, request: KeepNote, log: &mut Log) -> RequestOutcome {
        let (project, id) = (request.project.clone(), request.note.clone());
        match self.record().keep_note(request) {
            Ok((project, note)) => saved(project.clone(), Reply::NoteKept { project, note }),
            Err(error) => refused(project, id.unwrap_or_default(), error, log),
        }
    }

    pub(in super::super) fn forget_note(&mut self, request: ForgetNote, log: &mut Log) -> RequestOutcome {
        match self.record().forget_note(&request) {
            Ok(project) => saved(project, Reply::Ok),
            Err(error) => refused(request.project, request.note, error, log),
        }
    }
}
