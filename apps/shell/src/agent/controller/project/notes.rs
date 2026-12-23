// SPDX-License-Identifier: MIT
use super::{ProjectFormState, ProjectPanel};
use crate::agent::controller::types::{AgentEffect, FocusTarget};
use crate::agent::state::AgentState;
use crate::agent::types::{AgentCommand, NotesCommand, NotesEvent};
use crowbar_protocol::lever::{
    FindNotes, ForgetNote, ForkMessage, ForkPoint, FoundNotes, KeepNote, MAX_NOTE_BYTES, NoteDraft, NoteKind,
    ProjectNote, RestoreNote, message_link,
};
use std::sync::Arc;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NoteAction {
    Open(String),
    KeepText { text: String, source: Option<String> },
    KeepMessage { thread: String, point: ForkPoint },
    Write,
    Edit(String),
    Typed(NoteDraft),
    Save,
    Cancel,
    Search(String),
    Filter(Option<NoteKind>),
    Select(String),
    Step { up: bool },
    Forget(String),
    MissingFile(String),
    Undo,
}

impl NoteAction {
    pub(crate) fn opens(&self) -> bool {
        matches!(self, Self::Open(_) | Self::KeepText { .. } | Self::KeepMessage { .. })
    }
}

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
    selected: Option<String>,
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

    fn ask(&self, effects: &mut Vec<AgentEffect>) {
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

fn message_text(state: &AgentState, point: ForkPoint) -> Option<&str> {
    let turn = state.turns().iter().find(|turn| turn.turn == point.turn)?;
    let text = match point.message {
        ForkMessage::Message => &turn.message,
        ForkMessage::Reply => &turn.answer,
        ForkMessage::Steer(index) => &turn.steered.get(index as usize)?.text,
    };
    (!text.trim().is_empty()).then_some(text)
}

pub(crate) fn notes_project<'a>(state: &'a AgentState, project: &ProjectFormState) -> Option<&'a str> {
    state
        .open_thread_project()
        .filter(|id| project.get(id).is_some() && state.open_thread_summary().is_some_and(|row| !row.archived))
}

impl ProjectFormState {
    pub(crate) fn notes(&self) -> Option<&NotesPanel> {
        match &self.panel {
            ProjectPanel::Notes(notes) => Some(notes),
            _ => None,
        }
    }

    fn notes_mut(&mut self) -> Option<&mut NotesPanel> {
        match &mut self.panel {
            ProjectPanel::Notes(notes) => Some(notes),
            _ => None,
        }
    }

    pub(super) fn take_unsaved_note(&mut self) -> Option<(String, Box<NoteEdit>)> {
        let kept = self.unsaved_note.take();
        let Some(notes) = self.notes_mut() else {
            return kept;
        };
        let edit = notes.editing.take().filter(|edit| edit.changed());
        edit.map(|edit| (notes.project.clone(), edit)).or(kept)
    }

    fn open_notes(&mut self, project: String, edit: Option<NoteEdit>, effects: &mut Vec<AgentEffect>) {
        let unsaved = self
            .unsaved_note
            .take_if(|(of, _)| *of == project && edit.is_none())
            .map(|(_, edit)| edit);
        let notes = NotesPanel {
            project,
            editing: edit.map(Box::new).or(unsaved),
            ..NotesPanel::default()
        };
        notes.ask(effects);
        self.open(ProjectPanel::Notes(Box::new(notes)), effects);
    }

    fn show_note_step(effects: &mut Vec<AgentEffect>) {
        effects.push(AgentEffect::ProjectFormOpened);
        effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
    }

    fn save_note(&mut self, effects: &mut Vec<AgentEffect>) {
        let Some((project, edit)) = self
            .notes()
            .and_then(|notes| Some((notes.project.clone(), notes.editing.as_ref()?)))
        else {
            return;
        };
        match edit.draft.clone().checked() {
            Ok(draft) => {
                let request = KeepNote {
                    project,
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

    fn cancel_note(&mut self, effects: &mut Vec<AgentEffect>) {
        self.error = None;
        let Some(notes) = self.notes_mut() else {
            return;
        };
        let Some(edit) = notes.editing.take() else {
            return;
        };
        if edit.changed() {
            notes.undo = Some(NoteUndo::Discarded(edit));
        } else if edit.from_thread {
            self.close();
            effects.push(AgentEffect::Focus(FocusTarget::Composer));
            return;
        }
        Self::show_note_step(effects);
    }

    fn undo_note(&mut self, effects: &mut Vec<AgentEffect>) {
        self.error = None;
        let Some(notes) = self.notes_mut() else {
            return;
        };
        match notes.undo.take() {
            Some(NoteUndo::Forgotten(note)) => {
                notes.selected = Some(note.id.clone());
                let project = notes.project.clone();
                send(NotesCommand::Restore(RestoreNote { project, note }), effects);
            }
            Some(NoteUndo::Discarded(edit)) => {
                notes.editing = Some(edit);
                Self::show_note_step(effects);
            }
            None => {}
        }
    }

    fn keep_from_thread(
        &mut self,
        text: &str,
        source: Option<String>,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        let Some(project) = notes_project(state, self) else {
            return false;
        };
        let (text, shortened) = shortened(text);
        let draft = NoteDraft {
            text,
            source,
            ..NoteDraft::default()
        };
        let edit = NoteEdit {
            start: draft.clone(),
            draft,
            shortened,
            from_thread: true,
            ..NoteEdit::default()
        };
        self.open_notes(project.to_owned(), Some(edit), effects);
        true
    }

    pub(in crate::agent::controller) fn note_action(
        &mut self,
        action: NoteAction,
        state: &AgentState,
        effects: &mut Vec<AgentEffect>,
    ) -> bool {
        match action {
            NoteAction::Open(project) => {
                if self.get(&project).is_none() {
                    return false;
                }
                self.open_notes(project, None, effects);
                return true;
            }
            NoteAction::KeepText { text, source } => return self.keep_from_thread(&text, source, state, effects),
            NoteAction::KeepMessage { thread, point } => {
                let text = message_text(state, point).filter(|_| state.thread() == Some(&thread));
                let Some(text) = text else {
                    return false;
                };
                return self.keep_from_thread(text, message_link(&thread, point), state, effects);
            }
            _ => {}
        }
        let (saving, connected) = (self.saving, state.connected());
        let Some(notes) = self.notes_mut() else {
            return false;
        };
        match action {
            NoteAction::Typed(draft) => {
                let Some(edit) = notes.editing.as_mut().filter(|edit| edit.draft != draft) else {
                    return true;
                };
                edit.draft = draft;
                self.error = None;
            }
            NoteAction::Search(search) => {
                if notes.editing.is_none() && notes.search != search {
                    notes.search = search;
                    notes.selected = None;
                    notes.ask(effects);
                }
            }
            NoteAction::Filter(kind) => {
                notes.kind = kind;
                notes.selected = None;
                notes.ask(effects);
            }
            NoteAction::Select(id) => notes.selected = Some(id),
            NoteAction::Step { up } => notes.step(up),
            NoteAction::MissingFile(path) => {
                self.error = Some(format!("{path} is not in the project folder any more."))
            }
            _ if saving => return false,
            NoteAction::Cancel => self.cancel_note(effects),
            NoteAction::Write => {
                notes.editing = Some(Box::default());
                notes.undo = None;
                self.error = None;
                Self::show_note_step(effects);
            }
            NoteAction::Edit(id) => {
                let Some(note) = notes.notes().iter().find(|note| note.id == id).cloned() else {
                    return false;
                };
                notes.selected = Some(id);
                notes.editing = Some(Box::new(NoteEdit::of(note)));
                notes.undo = None;
                self.error = None;
                Self::show_note_step(effects);
            }
            _ if !connected => return false,
            NoteAction::Save => self.save_note(effects),
            NoteAction::Undo => self.undo_note(effects),
            NoteAction::Forget(id) => {
                let Some(note) = notes.drop_note(&id) else {
                    return false;
                };
                let request = ForgetNote {
                    project: notes.project.clone(),
                    note: id,
                    expected_revision: note.revision,
                };
                notes.undo = Some(NoteUndo::Forgotten(note));
                self.error = None;
                send(NotesCommand::Forget(request), effects);
                effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
            }
            NoteAction::Open(_) | NoteAction::KeepText { .. } | NoteAction::KeepMessage { .. } => {}
        }
        true
    }

    pub(in crate::agent::controller) fn notes_event(&mut self, event: NotesEvent, effects: &mut Vec<AgentEffect>) {
        effects.push(AgentEffect::NotifyDrawer);
        let saving = self.saving;
        let Some(notes) = self.notes_mut() else {
            if !matches!(event, NotesEvent::Found(_) | NotesEvent::Stale(_)) {
                self.saving = false;
            }
            return;
        };
        match event {
            NotesEvent::Found(found) => {
                let FoundNotes {
                    project,
                    search,
                    kind,
                    notes: list,
                    total,
                    ..
                } = found;
                if (FindNotes { project, search, kind }) == notes.query() {
                    notes.found = Some(FoundList {
                        notes: list.into(),
                        total,
                    });
                }
            }
            NotesEvent::Stale(project) if project == notes.project => notes.ask(effects),
            NotesEvent::Kept { project, note } if project == notes.project => {
                notes.selected = Some(note.id);
                let edited = saving && notes.editing.take().is_some();
                self.saving = false;
                self.error = None;
                if edited {
                    Self::show_note_step(effects);
                }
            }
            NotesEvent::Changed { project, note } if project == notes.project => {
                match (&mut notes.editing, note) {
                    (Some(edit), note) => {
                        edit.conflict = if note.is_some() {
                            NoteConflict::Changed
                        } else {
                            NoteConflict::Gone
                        };
                        edit.was = note;
                    }
                    (None, _) => {
                        notes.undo = None;
                        self.error = Some("That note changed somewhere else, so it was left as it is.".into());
                    }
                }
                self.saving = false;
                self.refresh_notes(effects);
            }
            NotesEvent::Stale(_) | NotesEvent::Kept { .. } | NotesEvent::Changed { .. } => self.saving = false,
        }
    }

    pub(in crate::agent::controller) fn refresh_notes(&self, effects: &mut Vec<AgentEffect>) {
        if let Some(notes) = self.notes() {
            notes.ask(effects);
        }
    }

    pub(in crate::agent::controller) fn changing_note(&self) -> bool {
        self.notes()
            .is_some_and(|notes| self.saving || matches!(notes.undo, Some(NoteUndo::Forgotten(_))))
    }

    pub(in crate::agent::controller) fn note_refused(&mut self, message: String, effects: &mut Vec<AgentEffect>) {
        if !std::mem::take(&mut self.saving)
            && let Some(notes) = self.notes_mut()
        {
            notes.undo = None;
            notes.ask(effects);
        }
        self.error = Some(message);
        effects.push(AgentEffect::NotifyDrawer);
    }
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
