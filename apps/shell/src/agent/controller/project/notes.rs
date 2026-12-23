// SPDX-License-Identifier: MIT
use super::note_drafts::{NoteDrafts, NoteEdit, Place};
use crate::agent::controller::types::{AgentEffect, FocusTarget, NoteAction};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, NotesCommand, NotesEvent};
use crowbar_protocol::lever::{
    FindNotes, ForgetNote, ForkMessage, ForkPoint, FoundNotes, KeepNote, MAX_NOTE_BYTES, NoteDraft, NoteKind,
    ProjectNote,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FoundList {
    pub(crate) notes: Arc<[ProjectNote]>,
    pub(crate) total: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Keep,
    Forget,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotesPanel {
    pub(crate) project: String,
    pub(crate) search: String,
    pub(crate) kind: Option<NoteKind>,
    pub(crate) found: Option<FoundList>,
    pub(crate) error: Option<String>,
    pub(crate) reading: bool,
    pending: Option<Pending>,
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

    pub(crate) fn saving(&self) -> bool {
        self.pending == Some(Pending::Keep)
    }

    fn keep(&mut self, request: Result<KeepNote, &'static str>, effects: &mut Vec<AgentEffect>) {
        self.error = None;
        match request {
            Ok(request) => {
                self.pending = Some(Pending::Keep);
                send(NotesCommand::Keep(request), effects);
            }
            Err(why) => self.error = Some(why.into()),
        }
    }

    fn forget(&mut self, id: String, drafts: &mut NoteDrafts, effects: &mut Vec<AgentEffect>) -> Turned {
        let Some(note) = self.drop_note(&id) else {
            return Turned::Refused;
        };
        let request = ForgetNote {
            project: self.project.clone(),
            note: id,
            expected_revision: note.revision,
        };
        drafts.forgot(&self.project, note);
        self.pending = Some(Pending::Forget);
        self.error = None;
        send(NotesCommand::Forget(request), effects);
        effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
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
            _ if self.saving() => return Turned::Refused,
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
                let Some(request) = drafts.save() else {
                    return Turned::Refused;
                };
                self.keep(request, effects);
                return Turned::Taken;
            }
            NoteAction::Undo if drafts.form().is_none() => {
                if let Some(request) = drafts.undo(&self.project, self.notes()) {
                    self.keep(request, effects);
                    return Turned::Taken;
                }
            }
            NoteAction::Forget(id) => return self.forget(id, drafts, effects),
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
        for note in &notes {
            self.kept(note, drafts, true, effects);
        }
        self.found = Some(FoundList {
            notes: notes.into(),
            total,
        });
    }

    fn kept(&mut self, note: &ProjectNote, drafts: &mut NoteDrafts, listed: bool, effects: &mut Vec<AgentEffect>) {
        let Some(settled) = drafts
            .saved(&self.project, note, listed)
            .filter(|settled| matches!(settled.place, Place::Form | Place::Forgotten))
        else {
            return;
        };
        self.pending.take_if(|pending| *pending == Pending::Keep);
        self.selected = Some(note.id.clone());
        self.error = (settled.place == Place::Forgotten && settled.lost_source)
            .then(|| "The note is back without its source, which can’t be used any more.".into());
        if settled.place == Place::Form && !settled.typed_on {
            show_step(effects);
        }
    }

    pub(super) fn hear(&mut self, event: NotesEvent, drafts: &mut NoteDrafts, effects: &mut Vec<AgentEffect>) {
        match event {
            NotesEvent::Found(found) => self.found(found, drafts, effects),
            NotesEvent::Kept { project, note } if project == self.project => {
                self.kept(&note, drafts, false, effects);
            }
            NotesEvent::Kept { project, note } => {
                drafts.saved(&project, &note, false);
            }
            NotesEvent::Stale(project) if project == self.project => {
                self.pending.take_if(|pending| *pending == Pending::Forget);
                self.ask(effects);
            }
            NotesEvent::Changed { project, note, now } if project == self.project => {
                let saving = self.saving();
                if let Some(edit) = drafts.form_mut().filter(|edit| saving && edit.corrects(&note)) {
                    edit.was = now;
                    edit.conflict = true;
                    self.pending = None;
                } else {
                    self.pending.take_if(|pending| *pending == Pending::Forget);
                    if now.is_some() {
                        drafts.still_kept(&note);
                        self.error = Some("That note changed somewhere else, so it was left as it is.".into());
                    }
                }
                self.ask(effects);
            }
            NotesEvent::Stale(_) | NotesEvent::Changed { .. } => {}
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(in crate::agent::controller) fn waits(&self) -> bool {
        self.pending.is_some() || self.reading
    }

    pub(in crate::agent::controller) fn refused(&mut self, message: String, effects: &mut Vec<AgentEffect>) {
        self.reading = false;
        if self.pending.take().is_some() {
            self.error = Some(message);
            self.ask(effects);
        } else {
            self.error.get_or_insert(message);
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn disconnected(&mut self) -> bool {
        self.reading = false;
        let lost = self.pending.take().is_some();
        if lost {
            self.error =
                Some("Lever disconnected before it confirmed the note. Check the notes, then try again.".into());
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
