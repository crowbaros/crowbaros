// SPDX-License-Identifier: MIT
use crate::agent::state::AgentState;
use crate::agent::types::{NoteReply, NotesCommand, RequestView, request_view};
use crowbar_protocol::lever::{ForgetNote, KeepNote, NoteDraft, ProjectNote, RequestLink};
use std::path::Path;

pub(super) const LOST: &str = "Lever disconnected before it confirmed the note. Check the notes, then try again.";
const CHANGED: &str = "That note changed somewhere else, so it was left as it is.";
const NO_SOURCE: &str = "The note is back without its source, which can’t be used any more.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteEdit {
    pub(crate) was: Option<ProjectNote>,
    pub(crate) draft: NoteDraft,
    pub(crate) conflict: bool,
    pub(crate) shortened: bool,
    pub(crate) from_agent: bool,
    pub(super) from_thread: bool,
    start: NoteDraft,
}

impl NoteEdit {
    pub(super) fn new(start: NoteDraft) -> Self {
        Self {
            draft: start.clone(),
            start,
            ..Self::default()
        }
    }

    fn of(note: ProjectNote) -> Self {
        Self {
            from_agent: note.from_agent,
            draft: note.draft(),
            start: note.draft(),
            was: Some(note),
            ..Self::default()
        }
    }

    pub(crate) fn must_be_read(&self) -> bool {
        self.from_agent && self.was.is_none()
    }

    fn changed(&self) -> bool {
        self.draft != self.start
    }

    fn corrects(&self, id: &str) -> bool {
        self.was.as_ref().is_some_and(|was| was.id == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    Card { refused: bool },
    Form,
    Left,
    Discarded,
    Forgotten,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Sent {
    request: String,
    keeps: Option<NoteDraft>,
    lost: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Unsaved {
    project: String,
    place: Place,
    asked: Option<RequestLink>,
    sent: Option<Sent>,
    edit: NoteEdit,
}

impl Unsaved {
    fn corrected(&self) -> Option<&ProjectNote> {
        self.edit.was.as_ref().filter(|_| self.place != Place::Forgotten)
    }

    fn send(&mut self, request: String, keeps: Option<NoteDraft>) -> Option<String> {
        self.sent = Some(Sent {
            request: request.clone(),
            keeps,
            lost: false,
        });
        Some(request)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteDrafts {
    unsaved: Vec<Unsaved>,
    requests: u64,
}

impl NoteDrafts {
    fn add(&mut self, project: &str, place: Place, edit: NoteEdit) {
        self.unsaved.push(Unsaved {
            project: project.to_owned(),
            place,
            asked: None,
            sent: None,
            edit,
        });
    }

    fn put(&mut self, at: usize, place: Place) {
        let mut unsaved = self.unsaved.remove(at);
        unsaved.place = place;
        self.unsaved.push(unsaved);
    }

    fn form_at(&self) -> Option<usize> {
        self.unsaved.iter().position(|unsaved| unsaved.place == Place::Form)
    }

    pub(crate) fn form(&self) -> Option<&NoteEdit> {
        self.form_at().map(|at| &self.unsaved[at].edit)
    }

    pub(super) fn form_mut(&mut self) -> Option<&mut NoteEdit> {
        self.form_at().map(|at| &mut self.unsaved[at].edit)
    }

    fn close_form(&mut self, place: Place) -> bool {
        let Some(at) = self.form_at() else { return false };
        let Unsaved { sent, edit, .. } = &self.unsaved[at];
        let changed = edit.changed();
        if changed || sent.as_ref().is_some_and(|sent| !sent.lost) {
            self.put(at, place);
        } else {
            self.unsaved.remove(at);
        }
        changed
    }

    pub(super) fn put_away(&mut self) {
        self.close_form(Place::Left);
    }

    pub(super) fn discard(&mut self) -> bool {
        self.close_form(Place::Discarded)
    }

    pub(super) fn begin(&mut self, project: &str, edit: NoteEdit) {
        self.put_away();
        self.add(project, Place::Form, edit);
    }

    pub(super) fn correct(&mut self, project: &str, note: ProjectNote) {
        self.put_away();
        let left = |unsaved: &Unsaved| unsaved.place == Place::Left && unsaved.edit.corrects(&note.id);
        match self.unsaved.iter().position(left) {
            Some(at) => self.put(at, Place::Form),
            None => self.add(project, Place::Form, NoteEdit::of(note)),
        }
    }

    fn left<'a>(&'a self, project: &'a str) -> impl DoubleEndedIterator<Item = usize> + 'a {
        let left = move |unsaved: &Unsaved| unsaved.place == Place::Left && unsaved.project == project;
        self.unsaved
            .iter()
            .enumerate()
            .filter_map(move |(at, unsaved)| left(unsaved).then_some(at))
    }

    pub(crate) fn unfinished(&self, project: &str) -> usize {
        self.left(project).count()
    }

    pub(super) fn resume(&mut self, project: &str) -> bool {
        let last = self.left(project).next_back().filter(|_| self.form().is_none());
        if let Some(at) = last {
            self.put(at, Place::Form);
        }
        last.is_some()
    }

    fn undo_at(&self, project: &str) -> Option<usize> {
        self.unsaved.iter().rposition(|unsaved| {
            let known = |sent: &Sent| sent.keeps.is_some() && !sent.lost;
            let gone = unsaved.sent.as_ref().is_none_or(known);
            unsaved.project == project
                && (unsaved.place == Place::Discarded || unsaved.place == Place::Forgotten && gone)
        })
    }

    pub(crate) fn undo_says(&self, project: &str) -> Option<&'static str> {
        self.undo_at(project).map(|at| match self.unsaved[at].place {
            Place::Forgotten => "Note forgotten.",
            _ => "Changes discarded.",
        })
    }

    pub(super) fn undo(&mut self, project: &str) -> Option<Result<NotesCommand, &'static str>> {
        let at = self.undo_at(project)?;
        if self.unsaved[at].place == Place::Forgotten {
            return Some(self.keep(at));
        }
        self.put(at, Place::Form);
        None
    }

    pub(super) fn save(&mut self) -> Option<Result<NotesCommand, &'static str>> {
        self.form_at().map(|at| self.keep(at))
    }

    fn send(&mut self, at: usize, keeps: Option<NoteDraft>) -> Option<String> {
        self.requests += 1;
        self.unsaved[at].send(format!("note-{}", self.requests), keeps)
    }

    fn keep(&mut self, at: usize) -> Result<NotesCommand, &'static str> {
        let draft = self.unsaved[at].edit.draft.clone().checked()?;
        let request = self.send(at, Some(draft.clone()));
        let unsaved = &self.unsaved[at];
        let was = unsaved.corrected();
        Ok(NotesCommand::Keep(KeepNote {
            project: unsaved.project.clone(),
            note: was.map(|note| note.id.clone()),
            expected_revision: was.map(|note| note.revision),
            draft,
            from_agent: was.is_none() && unsaved.edit.from_agent,
            request,
        }))
    }

    pub(super) fn forget(&mut self, project: &str, note: ProjectNote) -> NotesCommand {
        let (id, expected_revision, gone) = (note.id.clone(), note.revision, note.source_unavailable);
        self.unsaved
            .retain(|unsaved| unsaved.place != Place::Forgotten || !unsaved.edit.corrects(&id));
        let mut edit = NoteEdit::of(note);
        edit.draft.source.take_if(|_| gone);
        self.add(project, Place::Forgotten, edit);
        NotesCommand::Forget(ForgetNote {
            project: project.to_owned(),
            note: id,
            expected_revision,
            request: self.send(self.unsaved.len() - 1, None),
        })
    }

    pub(super) fn forgets(&self, id: &str) -> bool {
        self.unsaved
            .iter()
            .any(|unsaved| unsaved.place == Place::Forgotten && unsaved.edit.corrects(id))
    }

    fn in_flight(&self) -> impl Iterator<Item = &String> {
        self.unsaved.iter().filter_map(|unsaved| {
            let card = unsaved.asked.as_ref().map(|link| &link.request);
            let sent = unsaved.sent.as_ref().filter(|sent| !sent.lost)?;
            Some(&sent.request).filter(|request| Some(*request) != card)
        })
    }

    pub(crate) fn waits(&self) -> bool {
        self.in_flight().next().is_some()
    }

    pub(in crate::agent::controller) fn waits_for(&self, request: &String) -> bool {
        self.in_flight().any(|sent| sent == request)
    }

    pub(super) fn answer(&mut self, request: &str, reply: NoteReply) -> Option<(String, Option<String>)> {
        let sent = |unsaved: &Unsaved| unsaved.sent.as_ref().is_some_and(|sent| sent.request == request);
        let at = self.unsaved.iter().position(sent)?;
        let unsaved = &mut self.unsaved[at];
        let project = unsaved.project.clone();
        let says = match (unsaved.sent.take()?.keeps, reply) {
            (Some(sent), NoteReply::Kept { note, existing }) => self.kept(at, &sent, *note, existing),
            (Some(_), NoteReply::Changed(now)) => {
                unsaved.edit.was = now.map(|now| *now);
                unsaved.edit.conflict = true;
                None
            }
            (Some(_), NoteReply::Refused(why)) => {
                if unsaved.place == Place::Forgotten {
                    unsaved.place = Place::Left;
                    unsaved.edit.was = None;
                    unsaved.edit.start = NoteDraft::default();
                }
                Some(why)
            }
            (None, NoteReply::Changed(Some(_))) => {
                self.unsaved.remove(at);
                Some(CHANGED.into())
            }
            (None, NoteReply::Refused(why)) => {
                self.unsaved.remove(at);
                Some(why)
            }
            (_, NoteReply::Forgotten) | (None, _) => None,
        };
        Some((project, says))
    }

    fn kept(&mut self, at: usize, sent: &NoteDraft, note: ProjectNote, existing: bool) -> Option<String> {
        let Unsaved { place, edit, .. } = &mut self.unsaved[at];
        let had_source = edit.was.as_ref().is_some_and(|was| was.source.is_some());
        let says = (*place == Place::Forgotten && had_source && note.source.is_none()).then(|| NO_SOURCE.into());
        if edit.draft.clone().checked().as_ref() == Ok(sent) {
            self.unsaved.remove(at);
        } else {
            let next = if existing {
                NoteEdit::new(sent.clone())
            } else {
                NoteEdit::of(note)
            };
            let before = std::mem::replace(edit, next);
            edit.draft = before.draft;
            edit.from_agent |= before.from_agent;
        }
        says
    }

    pub(super) fn disconnected(&mut self) -> bool {
        let waited = self.waits();
        for sent in self.unsaved.iter_mut().filter_map(|unsaved| unsaved.sent.as_mut()) {
            sent.lost = true;
        }
        waited
    }

    pub(super) fn lost_replies(&self, project: &str, listed: &[ProjectNote], whole: bool) -> Vec<(String, NoteReply)> {
        let reply = |unsaved: &Unsaved| {
            let here = unsaved.project == project && !matches!(unsaved.place, Place::Card { .. });
            let sent = unsaved.sent.as_ref().filter(|sent| sent.lost && here)?;
            let corrected = unsaved.corrected();
            let found = listed.iter().find(|note| match &sent.keeps {
                Some(draft) => saved_as(corrected, draft, note),
                None => unsaved.edit.corrects(&note.id),
            });
            let reply = match (found, &sent.keeps) {
                (Some(note), Some(_)) => NoteReply::Kept {
                    note: Box::new(note.clone()),
                    existing: corrected.is_none(),
                },
                (Some(_), None) => NoteReply::Refused(LOST.into()),
                (None, _) if whole && unsaved.place == Place::Forgotten => NoteReply::Forgotten,
                (None, _) => return None,
            };
            Some((sent.request.clone(), reply))
        };
        self.unsaved.iter().filter_map(reply).collect()
    }

    fn card(&self, link: &RequestLink) -> Option<usize> {
        self.unsaved
            .iter()
            .position(|unsaved| matches!(unsaved.place, Place::Card { .. }) && unsaved.asked.as_ref() == Some(link))
    }

    pub(super) fn revise(&mut self, state: &AgentState, link: RequestLink, draft: NoteDraft) -> bool {
        let suggested = suggestion(state, &link).and_then(|(_, note)| note);
        let (Some(suggested), Some(project)) = (suggested, state.open_thread_project()) else {
            return false;
        };
        self.typed_in_card(project, link, suggested, draft)
    }

    fn typed_in_card(&mut self, project: &str, link: RequestLink, suggested: &NoteDraft, draft: NoteDraft) -> bool {
        let at = self.card(&link);
        if draft == *suggested {
            at.map(|at| self.unsaved.remove(at));
            return at.is_some();
        }
        let at = at.unwrap_or_else(|| {
            let place = Place::Card { refused: false };
            let edit = NoteEdit {
                from_agent: true,
                ..NoteEdit::new(suggested.clone())
            };
            self.add(project, place, edit);
            self.unsaved.len() - 1
        });
        let card = &mut self.unsaved[at];
        let changed = card.edit.draft != draft;
        card.asked = Some(link);
        card.edit.draft = draft;
        changed
    }

    pub(crate) fn revised(&self, link: &RequestLink) -> Option<&NoteDraft> {
        self.card(link).map(|at| &self.unsaved[at].edit.draft)
    }

    pub(in crate::agent::controller) fn answered(&mut self, link: &RequestLink, note: Option<&NoteDraft>) {
        if let Some(at) = self.card(link) {
            let card = &mut self.unsaved[at];
            card.sent = None;
            if note.is_some() {
                card.send(link.request.clone(), note.cloned());
            }
            card.place = Place::Card {
                refused: note.is_none(),
            };
        }
    }

    pub(crate) fn kept_from(&self, request: &str) -> bool {
        self.unsaved.iter().any(|unsaved| {
            unsaved.place == Place::Left && unsaved.asked.as_ref().is_some_and(|link| link.request == request)
        })
    }

    fn end_cards(&mut self, ended: impl Fn(&RequestLink) -> bool) {
        for at in (0..self.unsaved.len()).rev() {
            let unsaved = &self.unsaved[at];
            if let Place::Card { refused } = unsaved.place
                && unsaved.asked.as_ref().is_some_and(&ended)
            {
                self.put(at, if refused { Place::Discarded } else { Place::Left });
            }
        }
    }

    pub(in crate::agent::controller) fn settle(&mut self, state: &AgentState) {
        self.end_cards(|link| {
            state.thread() == Some(link.thread.as_str())
                && matches!(
                    suggestion(state, link),
                    Some((RequestView::Answered(_) | RequestView::Withdrawn, _))
                )
        });
    }

    pub(in crate::agent::controller) fn thread_ended(&mut self, thread: &str) {
        self.end_cards(|link| link.thread == thread);
    }
}

fn saved_as(was: Option<&ProjectNote>, sent: &NoteDraft, note: &ProjectNote) -> bool {
    let listed = note.draft();
    let Some(was) = was else { return *sent == listed };
    let same_file = match (&sent.source, &listed.source) {
        (Some(path), Some(inside)) => path.starts_with('/') && Path::new(path).ends_with(inside),
        _ => false,
    };
    let same_words = sent.kind == listed.kind && sent.text == listed.text;
    was.id == note.id && (*sent == listed || same_words && same_file && note.revision > was.revision)
}

fn suggestion<'a>(state: &'a AgentState, link: &RequestLink) -> Option<(RequestView, Option<&'a NoteDraft>)> {
    let turn = state.turns().iter().find(|turn| turn.turn == link.turn)?;
    let request = turn.requests.iter().find(|request| request.id == link.request)?;
    Some((request_view(&turn.state, request), request.note.as_deref()))
}

#[cfg(test)]
mod tests {
    use super::super::notes::{NotesPanel, Turned};
    use super::*;
    use crate::agent::controller::types::{AgentEffect, NoteAction};
    use crate::agent::types::{AgentCommand, NotesCommand, NotesEvent};
    use crowbar_protocol::lever::{FoundNotes, NoteKind};
    use proptest::prelude::*;
    use std::collections::VecDeque;

    const BOOK: &str = "book";
    const FOLDER: &str = "/work/Book/";

    #[derive(Clone, Copy, Debug)]
    enum Elsewhere {
        Change(usize),
        Forget(usize),
        KeepWhatIsTyped,
        Remove(bool),
    }

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Open,
        Close,
        Search(Option<usize>),
        Filter(bool),
        Write,
        Edit(usize),
        Forget(usize),
        Type(Option<usize>),
        Source,
        Save,
        Cancel,
        Undo,
        Resume,
        Card,
        AnswerCard(bool),
        CardEnds(bool),
        Reply,
        Fail,
        Disconnect(usize),
        Elsewhere(Elsewhere),
    }

    fn step() -> impl Strategy<Value = Step> {
        let elsewhere = prop_oneof![
            3 => (0..4_usize).prop_map(Elsewhere::Change),
            2 => (0..4_usize).prop_map(Elsewhere::Forget),
            2 => Just(Elsewhere::KeepWhatIsTyped),
            1 => any::<bool>().prop_map(Elsewhere::Remove),
        ];
        prop_oneof![
            4 => Just(Step::Open),
            2 => Just(Step::Close),
            2 => prop::option::of(0..4_usize).prop_map(Step::Search),
            2 => any::<bool>().prop_map(Step::Filter),
            3 => Just(Step::Write),
            4 => (0..4_usize).prop_map(Step::Edit),
            3 => (0..4_usize).prop_map(Step::Forget),
            9 => prop::option::weighted(0.4, 0..4_usize).prop_map(Step::Type),
            3 => Just(Step::Source),
            7 => Just(Step::Save),
            2 => Just(Step::Cancel),
            4 => Just(Step::Undo),
            2 => Just(Step::Resume),
            3 => Just(Step::Card),
            2 => any::<bool>().prop_map(Step::AnswerCard),
            2 => any::<bool>().prop_map(Step::CardEnds),
            18 => Just(Step::Reply),
            2 => Just(Step::Fail),
            2 => (0..4_usize).prop_map(Step::Disconnect),
            3 => elsewhere.prop_map(Step::Elsewhere),
        ]
    }

    #[derive(Clone)]
    enum Sent {
        Note(NotesCommand, Vec<usize>),
        Card(RequestLink, Option<NoteDraft>),
    }

    enum Reply {
        Found(FoundNotes),
        Note(NoteReply),
        Unheard,
    }

    #[derive(Clone, Debug, PartialEq)]
    enum Opened {
        New,
        On(String),
    }

    fn placed(draft: &NoteDraft) -> NoteDraft {
        let inside = |source: &String| source.strip_prefix(FOLDER).unwrap_or(source).to_owned();
        NoteDraft {
            source: draft.source.as_ref().map(inside),
            ..draft.clone()
        }
    }

    #[derive(Default)]
    struct World {
        panel: Option<NotesPanel>,
        drafts: NoteDrafts,
        lever: Vec<ProjectNote>,
        removed: bool,
        said: Vec<(String, String)>,
        made: Vec<(String, usize)>,
        done: Vec<String>,
        undone: Vec<(String, String)>,
        corrected: Vec<(String, String, u64)>,
        sent: VecDeque<Sent>,
        edits: Vec<Opened>,
        words: Vec<(String, usize)>,
        written: usize,
        card: Option<usize>,
        cards: usize,
    }

    impl World {
        fn new() -> Self {
            let mut world = Self::default();
            for text in ["one", "two", "three"] {
                world.add(&NoteDraft {
                    text: text.into(),
                    ..NoteDraft::default()
                });
            }
            world
        }

        fn text(&mut self) -> String {
            self.written += 1;
            format!("text {}", self.written)
        }

        fn edits_of(&self, text: &str) -> Vec<usize> {
            self.words
                .iter()
                .filter(|(word, _)| word == text)
                .map(|(_, edit)| *edit)
                .collect()
        }

        fn typing(&mut self, text: &str) -> Vec<usize> {
            if self.edits_of(text).is_empty() {
                self.edits.push(Opened::New);
                self.words.push((text.to_owned(), self.edits.len() - 1));
            }
            self.edits_of(text)
        }

        fn has(&self, id: &str) -> bool {
            self.lever.iter().any(|note| note.id == id)
        }

        fn note(&mut self, id: String, draft: &NoteDraft, revision: u64) -> ProjectNote {
            self.said.push((id.clone(), draft.text.clone()));
            let draft = placed(draft);
            ProjectNote {
                id,
                kind: draft.kind,
                text: draft.text,
                source: draft.source,
                source_unavailable: false,
                from_agent: false,
                created: 1,
                updated: 1,
                revision,
            }
        }

        fn add(&mut self, draft: &NoteDraft) -> (ProjectNote, bool) {
            if let Some(same) = self.lever.iter().find(|note| note.draft() == placed(draft)) {
                return (same.clone(), true);
            }
            let note = self.note(format!("n-{}", self.said.len()), draft, 1);
            self.lever.insert(0, note.clone());
            (note, false)
        }

        fn queue(&mut self, effects: Vec<AgentEffect>) {
            for effect in effects {
                if let AgentEffect::SendLeverCommand(AgentCommand::Notes(command)) = effect {
                    if let NotesCommand::Keep(KeepNote {
                        note: Some(id), draft, ..
                    }) = &command
                    {
                        let its_own = self.edits_of(&draft.text).into_iter().any(|edit| {
                            self.edits[edit] == Opened::On(id.clone()) || self.made.contains(&(id.clone(), edit))
                        });
                        assert!(its_own, "{} replaces {id}", draft.text);
                    }
                    let edits = match &command {
                        NotesCommand::Keep(request) => self.typing(&request.draft.text),
                        _ => Vec::new(),
                    };
                    self.sent.push_back(Sent::Note(command, edits));
                }
            }
        }

        fn with_panel(&mut self, act: impl FnOnce(&mut NotesPanel, &mut NoteDrafts, &mut Vec<AgentEffect>)) {
            let mut effects = Vec::new();
            if let Some(panel) = &mut self.panel {
                act(panel, &mut self.drafts, &mut effects);
            }
            self.queue(effects);
        }

        fn act(&mut self, action: NoteAction) {
            let mut left = false;
            self.with_panel(|panel, drafts, effects| {
                left = matches!(panel.act(action, drafts, true, effects), Turned::Left);
            });
            if left {
                self.close();
            }
        }

        fn close(&mut self) {
            self.drafts.put_away();
            self.panel = None;
        }

        fn told(&mut self, event: NotesEvent) {
            if self.panel.is_some() {
                self.with_panel(|panel, drafts, effects| {
                    panel.hear(event, drafts, effects);
                });
            } else if let NotesEvent::Answered(request, reply) = event {
                self.drafts.answer(&request, reply);
            }
        }

        fn hear(&mut self, sent: Sent, reply: Reply) {
            let reply = match reply {
                Reply::Found(found) => return self.told(NotesEvent::Found(found)),
                Reply::Unheard => return,
                Reply::Note(reply) => reply,
            };
            let request = match sent {
                Sent::Note(
                    NotesCommand::Keep(KeepNote { request, .. }) | NotesCommand::Forget(ForgetNote { request, .. }),
                    _,
                ) => request,
                Sent::Note(NotesCommand::Find(_), _) => {
                    return self.with_panel(|panel, _, effects| panel.unread("No.".into(), effects));
                }
                Sent::Card(..) if matches!(reply, NoteReply::Refused(_)) => return,
                Sent::Card(link, _) => Some(link.request),
            };
            let changes = matches!(reply, NoteReply::Kept { .. } | NoteReply::Forgotten);
            self.told(NotesEvent::Answered(request.unwrap(), reply));
            if changes {
                self.changed();
            }
        }

        fn changed(&mut self) {
            self.told(NotesEvent::Stale(BOOK.into()));
        }

        fn disconnect(&mut self) {
            let lost = self.drafts.disconnected();
            self.with_panel(|panel, _, _| {
                panel.disconnected(lost);
            });
        }

        fn settled(&self) {
            assert!(!self.sent.is_empty() || !self.drafts.waits(), "still pending");
            if let Some(at) = self.drafts.undo_at(BOOK)
                && let Unsaved {
                    place: Place::Forgotten,
                    edit,
                    ..
                } = &self.drafts.unsaved[at]
            {
                let id = &edit.was.as_ref().unwrap().id;
                assert!(!self.has(id), "{id} is not forgotten");
                let back = |note: &&ProjectNote| {
                    note.draft() == edit.draft && self.undone.contains(&(id.clone(), note.id.clone()))
                };
                assert!(self.lever.iter().find(back).is_none(), "{id} is back");
            }
            let listed = self.panel.as_ref().map_or(&[][..], NotesPanel::notes);
            for sent in self.drafts.unsaved.iter().filter_map(|unsaved| unsaved.sent.as_ref()) {
                let seen = |(request, id, revision): &(String, String, u64)| {
                    let saved = |note: &ProjectNote| note.id == *id && note.revision == *revision;
                    *request == sent.request && listed.iter().any(saved)
                };
                assert!(!self.corrected.iter().any(seen), "{} is still waited for", sent.request);
            }
        }

        fn holds(&self, text: &str) -> bool {
            self.drafts
                .unsaved
                .iter()
                .any(|unsaved| unsaved.edit.draft.text == text)
        }

        fn typed(&mut self, over: &str, repeats: Option<usize>) -> String {
            let repeated = repeats.and_then(|at| Some(self.lever.get(at)?.text.clone()));
            let text = repeated.filter(|text| !self.holds(text)).unwrap_or_else(|| self.text());
            let edits = self.typing(over);
            self.words.extend(edits.into_iter().map(|edit| (text.clone(), edit)));
            text
        }

        fn link(&self) -> Option<RequestLink> {
            let waits = !self.sent.iter().any(|sent| matches!(sent, Sent::Card(..)));
            self.card.filter(|_| waits).map(|card| RequestLink {
                thread: "t-1".into(),
                turn: 1,
                request: format!("r-{card}"),
                share: false,
            })
        }

        fn end_card(&mut self) {
            let ended = format!("r-{}", self.card.take().unwrap());
            self.drafts.end_cards(|link| link.request == ended);
        }

        fn undoes(&self, request: Option<&String>) -> Option<String> {
            let undo = |unsaved: &&Unsaved| {
                unsaved.place == Place::Forgotten && unsaved.sent.as_ref().map(|sent| &sent.request) == request
            };
            let forgotten = self.drafts.unsaved.iter().find(undo)?;
            forgotten.edit.was.as_ref().map(|was| was.id.clone())
        }

        fn serve(&mut self, sent: Sent) -> Reply {
            let refused = || Reply::Note(NoteReply::Refused("No.".into()));
            let changed = |now: Option<ProjectNote>| Reply::Note(NoteReply::Changed(now.map(Box::new)));
            let kept = |(note, existing)| {
                Reply::Note(NoteReply::Kept {
                    note: Box::new(note),
                    existing,
                })
            };
            match sent {
                Sent::Card(link, note) => {
                    let waits = self.card.is_some_and(|card| link.request == format!("r-{card}"));
                    if !waits || self.removed && note.is_some() {
                        return refused();
                    }
                    let reply = note.map_or(Reply::Unheard, |draft| {
                        let edits = self.edits_of(&draft.text);
                        kept(self.keep_new(&draft, edits))
                    });
                    self.end_card();
                    reply
                }
                Sent::Note(NotesCommand::Find(query), _) => {
                    let shown = |note: &&ProjectNote| {
                        query.search.as_ref().is_none_or(|word| note.text == *word)
                            && query.kind.is_none_or(|kind| note.kind == kind)
                    };
                    Reply::Found(FoundNotes {
                        notes: self.lever.iter().filter(shown).cloned().collect(),
                        total: self.lever.len(),
                        project: query.project,
                        name: "Book".into(),
                        search: query.search,
                        kind: query.kind,
                    })
                }
                Sent::Note(NotesCommand::Forget(request), _) => {
                    let now = self.lever.iter().find(|note| note.id == request.note).cloned();
                    if now.as_ref().is_none_or(|now| now.revision != request.expected_revision) {
                        return changed(now);
                    }
                    self.lever.retain(|note| note.id != request.note);
                    Reply::Note(NoteReply::Forgotten)
                }
                Sent::Note(NotesCommand::Keep(_), _) if self.removed => refused(),
                Sent::Note(NotesCommand::Keep(request), edits) => {
                    let Some(id) = request.note else {
                        let undone = self.undoes(request.request.as_ref());
                        let (note, existing) = self.keep_new(&request.draft, edits);
                        self.undone.extend(undone.map(|id| (id, note.id.clone())));
                        return kept((note, existing));
                    };
                    let at = self.lever.iter().position(|note| note.id == id);
                    let fresh = at.filter(|&at| Some(self.lever[at].revision) == request.expected_revision);
                    let Some(at) = fresh else {
                        return changed(at.map(|at| self.lever[at].clone()));
                    };
                    let same = self
                        .lever
                        .iter()
                        .find(|note| note.draft() == placed(&request.draft))
                        .cloned();
                    if same.as_ref().is_some_and(|same| same.id != id) {
                        return refused();
                    }
                    self.done.push(request.draft.text.clone());
                    let note = same.unwrap_or_else(|| {
                        let note = self.note(id, &request.draft, self.lever[at].revision + 1);
                        self.lever[at] = note.clone();
                        let saved = (request.request.unwrap(), note.id.clone(), note.revision);
                        self.corrected.push(saved);
                        note
                    });
                    kept((note, false))
                }
            }
        }

        fn keep_new(&mut self, draft: &NoteDraft, edits: Vec<usize>) -> (ProjectNote, bool) {
            let (note, existing) = self.add(draft);
            self.done.push(draft.text.clone());
            if !existing {
                self.made.extend(edits.into_iter().map(|edit| (note.id.clone(), edit)));
            }
            (note, existing)
        }

        fn elsewhere(&mut self, change: Elsewhere) {
            match change {
                Elsewhere::Change(at) if at < self.lever.len() => {
                    let (id, revision) = (self.lever[at].id.clone(), self.lever[at].revision);
                    let text = self.text();
                    self.lever[at] = self.note(
                        id,
                        &NoteDraft {
                            text,
                            ..NoteDraft::default()
                        },
                        revision + 1,
                    );
                }
                Elsewhere::Forget(at) if at < self.lever.len() => {
                    self.lever.remove(at);
                }
                Elsewhere::KeepWhatIsTyped => {
                    let typed = self.drafts.form().map(|edit| edit.draft.clone());
                    if let Some(draft) = typed.filter(|draft| !draft.text.is_empty()) {
                        self.add(&draft);
                    }
                }
                Elsewhere::Remove(removed) => self.removed = removed,
                _ => return,
            }
            self.changed();
        }

        fn take(&mut self, step: Step) {
            let listed = |world: &Self, at: usize| {
                let notes = world.panel.as_ref().map_or(&[][..], NotesPanel::notes);
                notes.get(at).cloned()
            };
            match step {
                Step::Open => {
                    self.close();
                    let mut effects = Vec::new();
                    self.panel = Some(NotesPanel::open(BOOK, &mut effects));
                    self.drafts.resume(BOOK);
                    self.queue(effects);
                }
                Step::Close => self.close(),
                Step::Search(at) => {
                    let word = at.and_then(|at| Some(self.lever.get(at)?.text.clone()));
                    self.act(NoteAction::Search(word.unwrap_or_default()));
                }
                Step::Filter(hides) => self.act(NoteAction::Filter(hides.then_some(NoteKind::Fact))),
                Step::Write => self.act(NoteAction::Write),
                Step::Edit(at) => {
                    let note = listed(self, at).filter(|_| self.drafts.form().is_none());
                    if let Some(ProjectNote { id, text, .. }) = note {
                        self.act(NoteAction::Edit(id.clone()));
                        if self.drafts.form().is_some_and(|edit| edit.draft.text == text) {
                            self.edits.push(Opened::On(id));
                            self.words.push((text, self.edits.len() - 1));
                        }
                    }
                }
                Step::Forget(at) => {
                    if let Some(note) = listed(self, at).filter(|_| self.drafts.form().is_none()) {
                        self.act(NoteAction::Forget(note.id));
                    }
                }
                Step::Type(repeats) => {
                    if let Some(draft) = self.drafts.form().map(|edit| edit.draft.clone()) {
                        let text = self.typed(&draft.text, repeats);
                        self.act(NoteAction::Typed(NoteDraft { text, ..draft.clone() }));
                        self.typed_over(&draft.text);
                    }
                }
                Step::Source => {
                    if let Some(draft) = self.drafts.form().map(|edit| edit.draft.clone()) {
                        let source = Some(format!("{FOLDER}plan.md"));
                        self.act(NoteAction::Typed(NoteDraft { source, ..draft }));
                    }
                }
                Step::Save => self.act(NoteAction::Save),
                Step::Cancel => self.act(NoteAction::Cancel),
                Step::Undo => self.act(NoteAction::Undo),
                Step::Resume => self.act(NoteAction::Resume),
                Step::Card => {
                    self.card.get_or_insert_with(|| {
                        self.cards += 1;
                        self.cards
                    });
                    if let Some(link) = self.link() {
                        let old = self.drafts.revised(&link).cloned().unwrap_or_default();
                        let text = self.typed(&old.text, None);
                        let draft = NoteDraft { text, ..old.clone() };
                        self.drafts.typed_in_card(BOOK, link, &NoteDraft::default(), draft);
                        self.typed_over(&old.text);
                    }
                }
                Step::AnswerCard(keep) => {
                    if let Some(link) = self.link() {
                        let note = self.drafts.revised(&link).cloned().filter(|_| keep);
                        self.drafts.answered(&link, note.as_ref());
                        self.sent.push_back(Sent::Card(link, note));
                    }
                }
                Step::CardEnds(kept) => {
                    if self.card.is_some() {
                        if kept {
                            let text = self.text();
                            self.add(&NoteDraft {
                                text,
                                ..NoteDraft::default()
                            });
                        }
                        self.end_card();
                    }
                }
                Step::Reply => {
                    if let Some(sent) = self.sent.pop_front() {
                        let reply = self.serve(sent.clone());
                        self.hear(sent, reply);
                    }
                }
                Step::Fail => {
                    if let Some(sent) = self.sent.pop_front() {
                        self.hear(sent, Reply::Note(NoteReply::Refused("No.".into())));
                    }
                }
                Step::Disconnect(arrived) => {
                    let sent = std::mem::take(&mut self.sent);
                    for sent in sent.into_iter().take(arrived) {
                        self.serve(sent);
                    }
                    self.disconnect();
                    self.with_panel(|panel, _, effects| panel.ask(effects));
                }
                Step::Elsewhere(change) => self.elsewhere(change),
            }
        }

        fn typed_over(&mut self, text: &str) {
            if !self.holds(text) {
                self.words.retain(|(word, _)| word != text);
            }
        }

        fn discarded(&self) -> usize {
            self.drafts
                .unsaved
                .iter()
                .filter(|unsaved| unsaved.place == Place::Discarded)
                .count()
        }

        fn run(steps: impl IntoIterator<Item = Step>) {
            let mut world = Self::new();
            for step in steps {
                let discarded = world.discarded();
                world.take(step);
                world.check();
                assert!(matches!(step, Step::Undo | Step::Reply) || world.discarded() >= discarded);
            }
            while !world.sent.is_empty() {
                world.take(Step::Reply);
                world.check();
            }
        }

        fn check(&self) {
            for (word, _) in &self.words {
                let edits = self.edits_of(word);
                let its_own = |id: &str| {
                    let of =
                        |edit: &usize| matches!(&self.edits[*edit], Opened::On(from) if from != id && self.has(from));
                    !edits.iter().all(of)
                };
                let saved = word.is_empty()
                    || self.done.contains(word)
                    || self.said.iter().any(|(id, said)| said == word && its_own(id));
                assert!(saved || self.holds(word), "{word} is lost");
            }
            assert!(self.panel.is_some() || self.drafts.form().is_none());
            assert!(
                self.drafts
                    .unsaved
                    .iter()
                    .filter(|unsaved| unsaved.place == Place::Form)
                    .count()
                    < 2
            );
            self.settled();
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]
        #[test]
        fn typed_words_stay_until_this_person_saves_them_and_reach_only_their_own_note(
            steps in prop::collection::vec(step(), 0..60),
        ) {
            World::run(steps);
        }
    }

    #[test]
    fn a_reply_ends_only_the_request_it_answers() {
        use Step::*;
        let same_note = [Open, Reply, Write, Type(Some(0)), Save, Type(None), Reply, Save];
        let refused = [Open, Reply, Write, Type(Some(0)), Save, Type(None), Fail, Reply, Save];
        let undone_at_once = [Open, Reply, Elsewhere(self::Elsewhere::Change(0)), Forget(0), Undo];
        let hidden = [
            Open,
            Reply,
            Forget(0),
            Disconnect(0),
            Search(Some(1)),
            Reply,
            Reply,
            Undo,
        ];
        let not_forgotten = [Open, Reply, Forget(0), Filter(true), Fail, Reply, Reply];
        let kept_twice = [
            Open,
            Reply,
            Write,
            Type(None),
            Elsewhere(self::Elsewhere::KeepWhatIsTyped),
            Save,
            Type(None),
            Disconnect(4),
            Reply,
            Save,
        ];
        let undone_unheard = [
            Open,
            Reply,
            Forget(0),
            Reply,
            Reply,
            Reply,
            Undo,
            Disconnect(9),
            Filter(true),
            Reply,
            Reply,
            Filter(false),
            Reply,
        ];
        let forgotten_twice = [
            Open,
            Reply,
            Disconnect(0),
            Forget(1),
            Reply,
            Reply,
            Forget(1),
            Reply,
            Reply,
            Undo,
        ];
        let moved = [Open, Reply, Edit(0), Source, Save, Disconnect(1), Reply];
        let forgotten_from_an_old_list = [
            Open,
            Reply,
            Forget(0),
            Reply,
            Forget(0),
            Reply,
            Reply,
            Undo,
            Filter(true),
            Reply,
            Reply,
            Forget(0),
        ];
        for steps in [
            &same_note[..],
            &refused,
            &undone_at_once,
            &hidden,
            &not_forgotten,
            &kept_twice,
            &undone_unheard,
            &forgotten_twice,
            &moved,
            &forgotten_from_an_old_list,
        ] {
            World::run(steps.iter().copied());
        }
    }

    #[test]
    fn an_undo_that_never_arrived_is_offered_again_once_the_whole_list_shows_the_note_is_gone() {
        use Step::*;
        let mut world = World::new();
        let offers = |world: &mut World, steps: &[Step]| {
            steps.iter().for_each(|step| world.take(*step));
            world.drafts.undo_says(BOOK)
        };
        let forgotten = Some("Note forgotten.");
        assert_eq!(offers(&mut world, &[Open, Reply, Forget(0), Reply, Reply]), forgotten);
        assert_eq!(offers(&mut world, &[Undo, Disconnect(0)]), None);
        assert_eq!(offers(&mut world, &[Filter(true), Reply, Reply]), None);
        assert_eq!(offers(&mut world, &[Filter(false), Reply]), forgotten);
        assert_eq!(offers(&mut world, &[Undo, Reply, Reply]), None);
        assert_eq!(world.lever.len(), 3);
    }

    #[test]
    fn a_note_being_forgotten_stays_out_of_a_list_read_before_it_was_gone() {
        use Step::*;
        let mut world = World::new();
        for step in [Open, Reply, Filter(false), Forget(0)] {
            world.take(step);
        }
        let shown = |world: &World| {
            let panel = world.panel.as_ref().unwrap();
            let ids: Vec<_> = panel.notes().iter().map(|note| note.id.clone()).collect();
            (ids, panel.found.as_ref().unwrap().total)
        };
        let without_it = (vec!["n-1".to_owned(), "n-0".to_owned()], 2);
        assert_eq!(shown(&world), without_it);
        world.take(Reply);
        assert!(world.has("n-2"), "Lever has not forgotten it yet");
        assert_eq!(shown(&world), without_it);
        world.take(Fail);
        world.take(Reply);
        assert_eq!(shown(&world).0, ["n-2", "n-1", "n-0"]);
    }

    #[test]
    fn a_lost_correction_is_settled_only_by_its_own_note_with_the_same_file() {
        let draft = |source: &str| NoteDraft {
            text: "one".into(),
            source: Some(source.into()),
            ..NoteDraft::default()
        };
        let mut world = World::new();
        let was = world.lever[0].clone();
        let saved = |sent: &str, listed: &str, revision| {
            let note = ProjectNote {
                source: Some(listed.into()),
                text: "one".into(),
                revision,
                ..was.clone()
            };
            saved_as(Some(&was), &draft(sent), &note)
        };
        assert!(saved("/work/Book/plan.md", "plan.md", 2));
        assert!(saved("plan.md", "plan.md", 1));
        assert!(!saved("/work/More/plan.md", "plan.md", 1));
        assert!(!saved("/work/Book/plan.md", "an.md", 2));
        assert!(!saved("docs/plan.md", "plan.md", 2));
        let (other, _) = world.add(&draft("plan.md"));
        assert!(!saved_as(Some(&was), &draft("/work/Book/plan.md"), &other));
        assert!(!saved_as(None, &draft("/work/More/plan.md"), &other));
    }
}
