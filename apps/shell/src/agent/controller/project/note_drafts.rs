// SPDX-License-Identifier: MIT
use super::notes::NoteEdit;
use crate::agent::state::AgentState;
use crate::agent::types::{RequestView, request_view};
use crowbar_protocol::lever::{NoteDraft, RequestLink};

#[derive(Clone, Debug, PartialEq, Eq)]
struct Unsaved {
    project: String,
    asked: Option<RequestLink>,
    waits: bool,
    edit: NoteEdit,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteDrafts(Vec<Unsaved>);

fn suggestion<'a>(state: &'a AgentState, link: &RequestLink) -> Option<(RequestView, Option<&'a NoteDraft>)> {
    let turn = state.turns().iter().find(|turn| turn.turn == link.turn)?;
    let request = turn.requests.iter().find(|request| request.id == link.request)?;
    Some((request_view(&turn.state, request), request.note.as_deref()))
}

impl NoteDrafts {
    fn waiting(&self, link: &RequestLink) -> Option<usize> {
        self.0
            .iter()
            .position(|kept| kept.waits && kept.asked.as_ref() == Some(link))
    }

    pub(super) fn keep(&mut self, project: &str, edits: Vec<NoteEdit>) {
        self.0.extend(edits.into_iter().map(|edit| Unsaved {
            project: project.to_owned(),
            asked: None,
            waits: false,
            edit,
        }));
    }

    pub(super) fn take(&mut self, project: &str) -> Vec<NoteEdit> {
        self.0
            .extract_if(.., |kept| kept.project == project && !kept.waits)
            .map(|kept| kept.edit)
            .collect()
    }

    pub(super) fn revise(&mut self, state: &AgentState, link: RequestLink, draft: NoteDraft) -> bool {
        let at = self.waiting(&link);
        if let Some(at) = at {
            if self.0[at].edit.draft == draft {
                return false;
            }
            self.0[at].edit.draft = draft;
            if !self.0[at].edit.changed() {
                self.0.remove(at);
            }
            return true;
        }
        let suggested = suggestion(state, &link).and_then(|(_, note)| note);
        let (Some(suggested), Some(project)) = (suggested, state.open_thread_project()) else {
            return false;
        };
        let edit = NoteEdit::revised(suggested.clone(), draft);
        if state.thread() != Some(link.thread.as_str()) || !edit.changed() {
            return false;
        }
        self.0.push(Unsaved {
            project: project.to_owned(),
            asked: Some(link),
            waits: true,
            edit,
        });
        true
    }

    pub(crate) fn revised(&self, link: &RequestLink) -> Option<&NoteDraft> {
        self.waiting(link).map(|at| &self.0[at].edit.draft)
    }

    pub(crate) fn kept_from(&self, request: &str) -> bool {
        self.0
            .iter()
            .any(|kept| !kept.waits && kept.asked.as_ref().is_some_and(|link| link.request == request))
    }

    pub(in crate::agent::controller) fn settle(&mut self, state: &AgentState) {
        self.0.retain_mut(|kept| {
            let link = kept.asked.as_ref().filter(|_| kept.waits);
            let Some(link) = link.filter(|link| state.thread() == Some(link.thread.as_str())) else {
                return true;
            };
            match suggestion(state, link) {
                Some((RequestView::Answered(_), _)) => return false,
                Some((RequestView::Withdrawn, _)) => kept.waits = false,
                _ => {}
            }
            true
        });
    }

    pub(in crate::agent::controller) fn thread_ended(&mut self, thread: &str) {
        for kept in &mut self.0 {
            kept.waits &= kept.asked.as_ref().is_none_or(|link| link.thread != thread);
        }
    }
}
