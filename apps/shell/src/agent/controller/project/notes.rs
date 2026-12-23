// SPDX-License-Identifier: MIT
use crate::agent::controller::types::{AgentEffect, FocusTarget, NoteAction};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, NotesCommand, NotesEvent};
use crowbar_protocol::lever::{
    FindNotes, ForgetNote, ForkMessage, ForkPoint, FoundNotes, KeepNote, MAX_NOTE_BYTES, NoteDraft, NoteKind,
    ProjectNote, RestoreNote,
};
use std::sync::Arc;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum NoteConflict {
    #[default]
    None,
    Changed,
    Gone,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteEdit {
    pub(crate) was: Option<ProjectNote>,
    pub(crate) draft: NoteDraft,
    pub(crate) conflict: NoteConflict,
    pub(crate) shortened: bool,
    from_thread: bool,
    start: NoteDraft,
}

impl NoteEdit {
    pub(super) fn passage(text: &str, source: Option<String>) -> Self {
        let (text, shortened) = shortened(text);
        let draft = NoteDraft {
            text,
            source,
            ..NoteDraft::default()
        };
        Self {
            start: draft.clone(),
            draft,
            shortened,
            from_thread: true,
            ..Self::default()
        }
    }

    fn of(note: ProjectNote) -> Self {
        Self {
            draft: note.draft(),
            start: note.draft(),
            was: Some(note),
            ..Self::default()
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.draft != self.start
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoteUndo {
    Forgotten(ProjectNote),
    Discarded(Box<NoteEdit>),
}

impl NoteUndo {
    pub(crate) fn says(&self) -> &'static str {
        match self {
            Self::Forgotten(_) => "Note forgotten.",
            Self::Discarded(_) => "Changes discarded.",
        }
    }
}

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
    pub(crate) editing: Option<Box<NoteEdit>>,
    pub(crate) undo: Option<NoteUndo>,
    pub(crate) saving: bool,
    pub(crate) error: Option<String>,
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

impl NotesPanel {
    fn query(&self) -> FindNotes {
        let search = self.search.trim();
        FindNotes {
            project: self.project.clone(),
            search: (!search.is_empty()).then(|| search.to_owned()),
            kind: self.kind,
        }
    }

    pub(in crate::agent::controller) fn ask(&self, effects: &mut Vec<AgentEffect>) {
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

    pub(super) fn open(project: String, edit: Option<Box<NoteEdit>>, effects: &mut Vec<AgentEffect>) -> Self {
        let notes = Self {
            project,
            editing: edit,
            ..Self::default()
        };
        notes.ask(effects);
        notes
    }

    pub(super) fn take_unsaved(&mut self) -> Option<(String, Box<NoteEdit>)> {
        let edit = self.editing.take().filter(|edit| edit.changed())?;
        Some((self.project.clone(), edit))
    }

    fn save(&mut self, effects: &mut Vec<AgentEffect>) {
        let Some(edit) = &self.editing else {
            return;
        };
        match edit.draft.clone().checked() {
            Ok(draft) => {
                let request = KeepNote {
                    project: self.project.clone(),
                    note: edit.was.as_ref().map(|note| note.id.clone()),
                    expected_revision: edit.was.as_ref().map(|note| note.revision),
                    draft,
                };
                self.saving = true;
                self.error = None;
                send(NotesCommand::Keep(request), effects);
            }
            Err(why) => self.error = Some(why.into()),
        }
    }

    fn edit(&mut self, edit: NoteEdit, effects: &mut Vec<AgentEffect>) {
        self.editing = Some(Box::new(edit));
        self.undo = None;
        self.error = None;
        show_step(effects);
    }

    fn cancel(&mut self, effects: &mut Vec<AgentEffect>) -> Turned {
        self.error = None;
        let Some(edit) = self.editing.take() else {
            return Turned::Taken;
        };
        if edit.changed() {
            self.undo = Some(NoteUndo::Discarded(edit));
        } else if edit.from_thread {
            return Turned::Left;
        }
        show_step(effects);
        Turned::Taken
    }

    fn undo(&mut self, effects: &mut Vec<AgentEffect>) {
        self.error = None;
        match self.undo.take() {
            Some(NoteUndo::Forgotten(note)) => {
                self.selected = Some(note.id.clone());
                let project = self.project.clone();
                send(NotesCommand::Restore(RestoreNote { project, note }), effects);
            }
            Some(NoteUndo::Discarded(edit)) => {
                self.editing = Some(edit);
                show_step(effects);
            }
            None => {}
        }
    }

    fn forget(&mut self, id: String, effects: &mut Vec<AgentEffect>) -> Turned {
        let Some(note) = self.drop_note(&id) else {
            return Turned::Refused;
        };
        let request = ForgetNote {
            project: self.project.clone(),
            note: id,
            expected_revision: note.revision,
        };
        self.undo = Some(NoteUndo::Forgotten(note));
        self.error = None;
        send(NotesCommand::Forget(request), effects);
        effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
        Turned::Taken
    }

    fn change(&mut self, action: NoteAction, connected: bool, effects: &mut Vec<AgentEffect>) -> Turned {
        match action {
            _ if self.saving => return Turned::Refused,
            NoteAction::Cancel => return self.cancel(effects),
            NoteAction::Write => self.edit(NoteEdit::default(), effects),
            NoteAction::Edit(id) => {
                let Some(note) = self.notes().iter().find(|note| note.id == id).cloned() else {
                    return Turned::Refused;
                };
                self.selected = Some(id);
                self.edit(NoteEdit::of(note), effects);
            }
            _ if !connected => return Turned::Refused,
            NoteAction::Save => self.save(effects),
            NoteAction::Undo => self.undo(effects),
            NoteAction::Forget(id) => return self.forget(id, effects),
            _ => return Turned::Refused,
        }
        Turned::Taken
    }

    pub(super) fn act(&mut self, action: NoteAction, connected: bool, effects: &mut Vec<AgentEffect>) -> Turned {
        match action {
            NoteAction::Typed(draft) => {
                if let Some(edit) = self.editing.as_mut().filter(|edit| edit.draft != draft) {
                    edit.draft = draft;
                    self.error = None;
                }
            }
            NoteAction::Search(search) => {
                if self.editing.is_none() && self.search != search {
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
            NoteAction::MissingFile(path) => {
                self.error = Some(format!("{path} is not in the project folder any more."));
            }
            action => return self.change(action, connected, effects),
        }
        Turned::Taken
    }

    pub(in crate::agent::controller) fn hear(&mut self, event: NotesEvent, effects: &mut Vec<AgentEffect>) {
        match event {
            NotesEvent::Found(found) => {
                let FoundNotes {
                    project,
                    search,
                    kind,
                    notes,
                    total,
                    ..
                } = found;
                if (FindNotes { project, search, kind }) == self.query() {
                    self.found = Some(FoundList {
                        notes: notes.into(),
                        total,
                    });
                }
            }
            NotesEvent::Stale(project) if project == self.project => self.ask(effects),
            NotesEvent::Kept { project, note } if project == self.project => {
                self.selected = Some(note.id);
                self.error = None;
                if std::mem::take(&mut self.saving) && self.editing.take().is_some() {
                    show_step(effects);
                }
            }
            NotesEvent::Changed { project, note } if project == self.project => {
                if let Some(edit) = self.editing.as_mut().filter(|_| self.saving) {
                    edit.conflict = if note.is_some() {
                        NoteConflict::Changed
                    } else {
                        NoteConflict::Gone
                    };
                    edit.was = note;
                } else {
                    self.undo = None;
                    self.error = Some("That note changed somewhere else, so it was left as it is.".into());
                }
                self.saving = false;
                self.ask(effects);
            }
            NotesEvent::Stale(_) | NotesEvent::Kept { .. } | NotesEvent::Changed { .. } => {}
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(in crate::agent::controller) fn waits(&self) -> bool {
        self.saving || matches!(self.undo, Some(NoteUndo::Forgotten(_)))
    }

    pub(in crate::agent::controller) fn refused(&mut self, message: String, effects: &mut Vec<AgentEffect>) {
        if !std::mem::take(&mut self.saving) {
            self.undo = None;
            self.ask(effects);
        }
        self.error = Some(message);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn disconnected(&mut self) -> bool {
        let saving = std::mem::take(&mut self.saving);
        if saving {
            self.error =
                Some("Lever disconnected before it confirmed the note. Check the notes, then try again.".into());
        }
        saving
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
