// SPDX-License-Identifier: MIT
use super::note_drafts::{LOST, NoteDrafts, NoteEdit};
use crate::agent::controller::types::{AgentEffect, FocusTarget, NoteAction};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, NoteReply, NotesCommand, NotesEvent};
use crowbar_protocol::lever::{
    FindNotes, ForkMessage, ForkPoint, FoundNotes, MAX_NOTE_BYTES, NoteDraft, NoteKind, ProjectNote,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoundList {
    pub(crate) notes: Arc<[ProjectNote]>,
    pub(crate) total: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotesPanel {
    pub(crate) project: String,
    pub(crate) search: String,
    pub(crate) kind: Option<NoteKind>,
    pub(crate) found: Option<FoundList>,
    pub(crate) error: Option<String>,
    pub(crate) reading: bool,
    selected: Option<String>,
}

pub(super) enum Turned {
    Taken,
    Refused,
    Left,
}

fn show_step(effects: &mut Vec<AgentEffect>) {
    effects.push(AgentEffect::ProjectFormOpened);
    effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
}

fn send(command: NotesCommand, effects: &mut Vec<AgentEffect>) {
    effects.push(AgentEffect::SendLeverCommand(AgentCommand::Notes(command)));
}

pub(super) fn passage(text: &str, source: Option<String>) -> NoteEdit {
    let (text, shortened) = shortened(text);
    let draft = NoteDraft {
        text,
        source,
        ..NoteDraft::default()
    };
    let mut edit = NoteEdit::new(draft);
    edit.shortened = shortened;
    edit.from_thread = true;
    edit
}

impl NotesPanel {
    fn query(&self) -> FindNotes {
        let search = self.search.trim();
        FindNotes {
            project: self.project.clone(),
            search: (!search.is_empty()).then(|| search.to_owned()),
            kind: self.kind,
        }
    }

    pub(in crate::agent::controller) fn ask(&mut self, effects: &mut Vec<AgentEffect>) {
        self.reading = true;
        send(NotesCommand::Find(self.query()), effects);
    }

    pub(crate) fn notes(&self) -> &[ProjectNote] {
        self.found.as_ref().map_or(&[], |found| &found.notes)
    }

    pub(crate) fn selected(&self) -> Option<usize> {
        let notes = self.notes();
        let chosen = self.selected.as_ref();
        notes
            .iter()
            .position(|note| Some(&note.id) == chosen)
            .or_else(|| (!notes.is_empty()).then_some(0))
    }

    fn step(&mut self, up: bool) {
        if let Some(at) = self.selected() {
            let next = if up {
                at.saturating_sub(1)
            } else {
                (at + 1).min(self.notes().len() - 1)
            };
            self.selected = self.notes().get(next).map(|note| note.id.clone());
        }
    }

    fn drop_note(&mut self, id: &str) -> Option<ProjectNote> {
        let at = self.notes().iter().position(|note| note.id == id)?;
        let found = self.found.as_mut()?;
        let mut notes = found.notes.to_vec();
        let note = notes.remove(at);
        self.selected = notes
            .get(at.min(notes.len().saturating_sub(1)))
            .map(|note| note.id.clone());
        found.notes = notes.into();
        found.total = found.total.saturating_sub(1);
        Some(note)
    }

    pub(super) fn open(project: &str, effects: &mut Vec<AgentEffect>) -> Self {
        let mut notes = Self {
            project: project.to_owned(),
            ..Self::default()
        };
        notes.ask(effects);
        notes
    }

    fn send(&mut self, command: Result<NotesCommand, &'static str>, effects: &mut Vec<AgentEffect>) -> Turned {
        self.error = command.as_ref().err().map(|why| (*why).into());
        if let Ok(command) = command {
            send(command, effects);
        }
        Turned::Taken
    }

    fn change(
        &mut self,
        action: NoteAction,
        drafts: &mut NoteDrafts,
        connected: bool,
        effects: &mut Vec<AgentEffect>,
    ) -> Turned {
        match action {
            _ if drafts.waits() => return Turned::Refused,
            NoteAction::Cancel => {
                let from_thread = drafts.form().is_some_and(|edit| edit.from_thread);
                if !drafts.discard() && from_thread {
                    return Turned::Left;
                }
            }
            NoteAction::Write => drafts.begin(&self.project, NoteEdit::default()),
            NoteAction::Resume if drafts.resume(&self.project) => {}
            NoteAction::Edit(id) => {
                let Some(note) = self.notes().iter().find(|note| note.id == id).cloned() else {
                    return Turned::Refused;
                };
                self.selected = Some(id);
                drafts.correct(&self.project, note);
            }
            _ if !connected => return Turned::Refused,
            NoteAction::Save => {
                let command = drafts.save();
                return command.map_or(Turned::Refused, |command| self.send(command, effects));
            }
            NoteAction::Undo if drafts.form().is_none() => {
                if let Some(command) = drafts.undo(&self.project) {
                    return self.send(command, effects);
                }
            }
            NoteAction::Forget(id) => {
                let Some(note) = self.drop_note(&id) else {
                    return Turned::Refused;
                };
                effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
                return self.send(Ok(drafts.forget(&self.project, note)), effects);
            }
            _ => return Turned::Refused,
        }
        self.error = None;
        show_step(effects);
        Turned::Taken
    }

    pub(super) fn act(
        &mut self,
        action: NoteAction,
        drafts: &mut NoteDrafts,
        connected: bool,
        effects: &mut Vec<AgentEffect>,
    ) -> Turned {
        match action {
            NoteAction::Typed(draft) => {
                if let Some(edit) = drafts.form_mut().filter(|edit| edit.draft != draft) {
                    edit.draft = draft;
                    self.error = None;
                }
            }
            NoteAction::Search(search) => {
                if drafts.form().is_none() && self.search != search {
                    self.search = search;
                    self.selected = None;
                    self.ask(effects);
                }
            }
            NoteAction::Filter(kind) => {
                self.kind = kind;
                self.selected = None;
                self.ask(effects);
            }
            NoteAction::Select(id) => self.selected = Some(id),
            NoteAction::Step { up } => self.step(up),
            NoteAction::Unopened(path) => {
                self.error = Some(format!(
                    "Could not open {path}. Check that it is still in the project folder."
                ));
            }
            action => return self.change(action, drafts, connected, effects),
        }
        Turned::Taken
    }

    fn found(&mut self, found: FoundNotes, drafts: &mut NoteDrafts, effects: &mut Vec<AgentEffect>) {
        let FoundNotes {
            project,
            search,
            kind,
            notes,
            total,
            ..
        } = found;
        if (FindNotes { project, search, kind }) != self.query() {
            return;
        }
        self.reading = false;
        let whole = self.search.trim().is_empty() && self.kind.is_none();
        for (request, reply) in drafts.lost_replies(&self.project, &notes, whole) {
            self.error = None;
            self.answered(&request, reply, drafts, effects);
        }
        let listed = notes.len();
        let notes: Vec<_> = notes.into_iter().filter(|note| !drafts.forgets(&note.id)).collect();
        self.found = Some(FoundList {
            total: total.saturating_sub(listed - notes.len()),
            notes: notes.into(),
        });
    }

    fn answered(
        &mut self,
        request: &str,
        reply: NoteReply,
        drafts: &mut NoteDrafts,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<String> {
        let editing = drafts.form().is_some();
        let unchanged = matches!(reply, NoteReply::Changed(_) | NoteReply::Refused(_));
        let kept = match &reply {
            NoteReply::Kept { note, .. } => Some(note.id.clone()),
            _ => None,
        };
        let (project, says) = drafts.answer(request, reply)?;
        if project != self.project {
            return says;
        }
        self.selected = kept.or_else(|| self.selected.take());
        self.error = says.or_else(|| self.error.take());
        if unchanged {
            self.ask(effects);
        }
        if editing && drafts.form().is_none() {
            show_step(effects);
        }
        None
    }

    pub(super) fn hear(
        &mut self,
        event: NotesEvent,
        drafts: &mut NoteDrafts,
        effects: &mut Vec<AgentEffect>,
    ) -> Option<String> {
        match event {
            NotesEvent::Found(found) => self.found(found, drafts, effects),
            NotesEvent::Answered(request, reply) => return self.answered(&request, reply, drafts, effects),
            NotesEvent::Stale(project) if project == self.project => self.ask(effects),
            NotesEvent::Stale(_) => {}
        }
        None
    }

    pub(in crate::agent::controller) fn unread(&mut self, message: String, effects: &mut Vec<AgentEffect>) {
        self.reading = false;
        self.error.get_or_insert(message);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn disconnected(&mut self, lost: bool) -> bool {
        self.reading = false;
        if lost {
            self.error = Some(LOST.into());
        }
        lost
    }
}

fn shortened(text: &str) -> (String, bool) {
    let text = text.trim();
    if text.len() <= MAX_NOTE_BYTES {
        return (text.to_owned(), false);
    }
    let cut = &text[..text.floor_char_boundary(MAX_NOTE_BYTES)];
    let end = cut.rfind(char::is_whitespace).filter(|end| *end > MAX_NOTE_BYTES / 2);
    (cut[..end.unwrap_or(cut.len())].trim_end().to_owned(), true)
}

pub(super) fn message_text(state: &AgentState, point: ForkPoint) -> Option<&str> {
    let turn = state.turns().iter().find(|turn| turn.turn == point.turn)?;
    let text = match point.message {
        ForkMessage::Message => &turn.message,
        ForkMessage::Reply => &turn.answer,
        ForkMessage::Steer(index) => &turn.steered.get(index as usize)?.text,
    };
    (!text.trim().is_empty()).then_some(text)
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    proptest! {
        #[test]
        fn a_long_passage_is_cut_between_words_and_always_fits(text in "[a-zé \n]{0,6000}") {
            let (kept, cut) = shortened(&text);
            prop_assert!(kept.len() <= MAX_NOTE_BYTES);
            prop_assert!(text.trim().starts_with(&kept));
            prop_assert_eq!(cut, text.trim().len() > MAX_NOTE_BYTES);
            prop_assert!(cut || kept == text.trim());
        }
    }
}
