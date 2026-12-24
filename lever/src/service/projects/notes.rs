use super::super::wire::{RequestOutcome, error_outcome, error_outcome_for_request, notes_changed, store_failed};
use super::{Service, answer};
use crate::log::Log;
use crate::store::NoteError;
use crowbar_protocol::lever::{ErrorCode, FindNotes, ForgetNote, KeepNote, MAX_NOTE_SEARCH_BYTES, Reply};

fn refused(project: String, note: String, request: Option<String>, error: NoteError, log: &mut Log) -> RequestOutcome {
    let refuse = |code, message: &str| match &request {
        Some(request) => error_outcome_for_request(code, message, request),
        None => error_outcome(code, message),
    };
    match error {
        NoteError::Refused(message) => refuse(ErrorCode::Refused, message),
        NoteError::Changed(now) => answer(Reply::NoteChanged {
            project,
            note,
            now: now.map(|now| *now),
            request,
        }),
        NoteError::Storage(why) => {
            store_failed(log, &why);
            refuse(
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
            Err(error) => refused(query.project, String::new(), None, error, log),
        }
    }

    pub(in super::super) fn keep_note(&mut self, request: KeepNote, log: &mut Log) -> RequestOutcome {
        let (project, id, asked) = (request.project.clone(), request.note.clone(), request.request.clone());
        match self.record().keep_note(request) {
            Ok((project, note, existing)) => saved(
                project.clone(),
                Reply::NoteKept {
                    project,
                    note,
                    existing,
                    request: asked,
                },
            ),
            Err(error) => refused(project, id.unwrap_or_default(), asked, error, log),
        }
    }

    pub(in super::super) fn forget_note(&mut self, request: ForgetNote, log: &mut Log) -> RequestOutcome {
        match self.record().forget_note(&request) {
            Ok(project) => saved(
                project.clone(),
                Reply::NoteForgotten {
                    project,
                    note: request.note,
                    request: request.request,
                },
            ),
            Err(error) => refused(request.project, request.note, request.request, error, log),
        }
    }
}
