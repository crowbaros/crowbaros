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

    pub(super) fn revised(suggested: NoteDraft, draft: NoteDraft) -> Self {
        Self {
            draft,
            start: suggested,
            ..Self::default()
        }
    }

    pub(crate) fn changed(&self) -> bool {
        self.draft != self.start
    }

    pub(crate) fn changed_elsewhere(&self) -> String {
        let now = self.was.as_ref().map_or_default(ProjectNote::draft);
        let changed = [
            ("kind", now.kind != self.start.kind),
            ("text", now.text != self.start.text),
            ("source", now.source != self.start.source),
        ];
        let named: Vec<_> = changed
            .into_iter()
            .filter_map(|(part, on)| on.then_some(part))
            .collect();
        match named.as_slice() {
            [] => "This note changed somewhere else and back.".into(),
            [parts @ .., last] if !parts.is_empty() => {
                format!(
                    "The {} and {last} of this note changed somewhere else.",
                    parts.join(", ")
                )
            }
            parts => format!("The {} of this note changed somewhere else.", parts.concat()),
        }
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

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Pending {
    Save,
    Forget,
    Restore,
    Check,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NotesPanel {
    pub(crate) project: String,
    pub(crate) search: String,
    pub(crate) kind: Option<NoteKind>,
    pub(crate) found: Option<FoundList>,
    pub(crate) editing: Option<Box<NoteEdit>>,
    pub(crate) undo: Option<NoteUndo>,
    pub(crate) error: Option<String>,
    drafts: Vec<NoteEdit>,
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

    pub(super) fn open(
        project: String,
        edit: Option<Box<NoteEdit>>,
        mut drafts: Vec<NoteEdit>,
        effects: &mut Vec<AgentEffect>,
    ) -> Self {
        let notes = Self {
            project,
            editing: edit.or_else(|| drafts.pop().map(Box::new)),
            drafts,
            ..Self::default()
        };
        notes.ask(effects);
        notes
    }

    pub(super) fn take_unsaved(&mut self) -> Vec<NoteEdit> {
        let edit = self.editing.take().filter(|edit| edit.changed());
        self.drafts.drain(..).chain(edit.map(|edit| *edit)).collect()
    }

    pub(crate) fn unsaved(&self) -> usize {
        self.drafts.len()
    }

    pub(crate) fn saving(&self) -> bool {
        self.pending == Some(Pending::Save)
    }

    fn forgotten(&self, id: &str) -> bool {
        matches!(&self.undo, Some(NoteUndo::Forgotten(note)) if note.id == id)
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
                self.pending = Some(Pending::Save);
                self.error = None;
                send(NotesCommand::Keep(request), effects);
            }
            Err(why) => self.error = Some(why.into()),
        }
    }

    fn edit(&mut self, edit: Box<NoteEdit>, effects: &mut Vec<AgentEffect>) {
        self.editing = Some(edit);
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
        if let Some(NoteUndo::Forgotten(note)) = &self.undo {
            let (project, note) = (self.project.clone(), note.clone());
            self.selected = Some(note.id.clone());
            self.pending = Some(Pending::Restore);
            send(NotesCommand::Restore(RestoreNote { project, note }), effects);
        } else if let Some(NoteUndo::Discarded(edit)) = self.undo.take() {
            self.edit(edit, effects);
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
        self.pending = Some(Pending::Forget);
        self.error = None;
        send(NotesCommand::Forget(request), effects);
        effects.push(AgentEffect::Focus(FocusTarget::ProjectName));
        Turned::Taken
    }

    fn change(&mut self, action: NoteAction, connected: bool, effects: &mut Vec<AgentEffect>) -> Turned {
        match action {
            _ if matches!(self.pending, Some(Pending::Save | Pending::Restore)) => return Turned::Refused,
            NoteAction::Cancel => return self.cancel(effects),
            NoteAction::Write => self.edit(Box::default(), effects),
            NoteAction::Resume => {
                let Some(edit) = self.drafts.pop() else {
                    return Turned::Refused;
                };
                self.edit(Box::new(edit), effects);
            }
            NoteAction::Edit(id) => {
                let Some(note) = self.notes().iter().find(|note| note.id == id).cloned() else {
                    return Turned::Refused;
                };
                let started = |edit: &NoteEdit| edit.was.as_ref().is_some_and(|was| was.id == id);
                let edit = match self.drafts.iter().position(started) {
                    Some(at) => self.drafts.remove(at),
                    None => NoteEdit::of(note),
                };
                self.selected = Some(id);
                self.edit(Box::new(edit), effects);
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
                    if self.pending.take_if(|pending| *pending == Pending::Check).is_some()
                        && notes.iter().any(|note| self.forgotten(&note.id))
                    {
                        self.undo = None;
                    }
                    self.found = Some(FoundList {
                        notes: notes.into(),
                        total,
                    });
                }
            }
            NotesEvent::Stale(project) if project == self.project => {
                self.pending.take_if(|pending| *pending == Pending::Forget);
                self.ask(effects);
            }
            NotesEvent::Kept { project, note } if project == self.project => {
                self.error = None;
                if self.forgotten(&note.id) {
                    self.undo = None;
                }
                self.selected = Some(note.id);
                if self.pending.take() == Some(Pending::Save) && self.editing.take().is_some() {
                    show_step(effects);
                }
            }
            NotesEvent::Changed { project, note } if project == self.project => {
                if let Some(edit) = self.editing.as_mut().filter(|_| self.pending == Some(Pending::Save)) {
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
                self.pending = None;
                self.ask(effects);
            }
            NotesEvent::Stale(_) | NotesEvent::Kept { .. } | NotesEvent::Changed { .. } => {}
        }
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(in crate::agent::controller) fn waits(&self) -> bool {
        matches!(self.pending, Some(Pending::Save | Pending::Forget | Pending::Restore))
    }

    pub(in crate::agent::controller) fn refused(&mut self, message: String, effects: &mut Vec<AgentEffect>) {
        if self.pending.take() == Some(Pending::Forget) {
            self.pending = Some(Pending::Check);
            self.ask(effects);
        }
        self.error = Some(message);
        effects.push(AgentEffect::NotifyDrawer);
    }

    pub(super) fn disconnected(&mut self) -> bool {
        let lost = self.waits();
        if lost {
            let saving = self.pending.take() == Some(Pending::Save);
            self.pending = (!saving).then_some(Pending::Check);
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
