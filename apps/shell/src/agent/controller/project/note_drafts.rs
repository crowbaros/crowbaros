// SPDX-License-Identifier: MIT
use crate::agent::state::AgentState;
use crate::agent::types::{RequestView, request_view};
use crowbar_protocol::lever::{KeepNote, NoteDraft, ProjectNote, RequestLink};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteEdit {
    pub(crate) was: Option<ProjectNote>,
    pub(crate) draft: NoteDraft,
    pub(crate) conflict: bool,
    pub(crate) shortened: bool,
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
            was: Some(note.clone()),
            ..Self::new(note.draft())
        }
    }

    fn changed(&self) -> bool {
        self.draft != self.start
    }

    pub(super) fn corrects(&self, id: &str) -> bool {
        self.was.as_ref().is_some_and(|was| was.id == id)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Place {
    Card { refused: bool },
    Form,
    Left,
    Discarded,
    Forgotten,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Unsaved {
    project: String,
    place: Place,
    asked: Option<RequestLink>,
    sent: Option<NoteDraft>,
    edit: NoteEdit,
}

pub(super) struct Settled {
    pub(super) place: Place,
    pub(super) typed_on: bool,
    pub(super) lost_source: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct NoteDrafts(Vec<Unsaved>);

impl NoteDrafts {
    fn add(&mut self, project: &str, place: Place, edit: NoteEdit) {
        self.0.push(Unsaved {
            project: project.to_owned(),
            place,
            asked: None,
            sent: None,
            edit,
        });
    }

    fn put(&mut self, at: usize, place: Place) {
        let mut unsaved = self.0.remove(at);
        unsaved.place = place;
        self.0.push(unsaved);
    }

    fn form_at(&self) -> Option<usize> {
        self.0.iter().position(|unsaved| unsaved.place == Place::Form)
    }

    pub(crate) fn form(&self) -> Option<&NoteEdit> {
        self.form_at().map(|at| &self.0[at].edit)
    }

    pub(super) fn form_mut(&mut self) -> Option<&mut NoteEdit> {
        self.form_at().map(|at| &mut self.0[at].edit)
    }

    fn close_form(&mut self, place: Place) -> bool {
        let Some(at) = self.form_at() else { return false };
        let changed = self.0[at].edit.changed();
        if changed {
            self.put(at, place);
        } else {
            self.0.remove(at);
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
        match self.0.iter().position(left) {
            Some(at) => self.put(at, Place::Form),
            None => self.add(project, Place::Form, NoteEdit::of(note)),
        }
    }

    fn left<'a>(&'a self, project: &'a str) -> impl DoubleEndedIterator<Item = usize> + 'a {
        let left = move |unsaved: &Unsaved| unsaved.place == Place::Left && unsaved.project == project;
        self.0
            .iter()
            .enumerate()
            .filter_map(move |(at, unsaved)| left(unsaved).then_some(at))
    }

    pub(crate) fn unsaved(&self, project: &str) -> usize {
        self.left(project).count()
    }

    pub(super) fn resume(&mut self, project: &str) -> bool {
        let last = self.left(project).next_back().filter(|_| self.form().is_none());
        if let Some(at) = last {
            self.put(at, Place::Form);
        }
        last.is_some()
    }

    pub(super) fn forgot(&mut self, project: &str, note: ProjectNote) {
        self.add(project, Place::Forgotten, NoteEdit::of(note));
    }

    pub(super) fn still_kept(&mut self, id: &str) {
        self.0
            .retain(|unsaved| unsaved.place != Place::Forgotten || !unsaved.edit.corrects(id));
    }

    fn undo_at(&self, project: &str, listed: &[ProjectNote]) -> Option<usize> {
        self.0.iter().rposition(|unsaved| {
            unsaved.project == project
                && match unsaved.place {
                    Place::Discarded => true,
                    Place::Forgotten => !listed.iter().any(|note| unsaved.edit.corrects(&note.id)),
                    _ => false,
                }
        })
    }

    pub(crate) fn undo_says(&self, project: &str, listed: &[ProjectNote]) -> Option<&'static str> {
        self.undo_at(project, listed).map(|at| match self.0[at].place {
            Place::Forgotten => "Note forgotten.",
            _ => "Changes discarded.",
        })
    }

    pub(super) fn undo(&mut self, project: &str, listed: &[ProjectNote]) -> Option<Result<KeepNote, &'static str>> {
        let at = self.undo_at(project, listed)?;
        if self.0[at].place == Place::Forgotten {
            return Some(self.request(at));
        }
        self.put(at, Place::Form);
        None
    }

    pub(super) fn save(&mut self) -> Option<Result<KeepNote, &'static str>> {
        self.form_at().map(|at| self.request(at))
    }

    fn request(&mut self, at: usize) -> Result<KeepNote, &'static str> {
        let unsaved = &mut self.0[at];
        let draft = unsaved.edit.draft.clone().checked()?;
        unsaved.sent = Some(draft.clone());
        let undo = unsaved.place == Place::Forgotten;
        let was = unsaved.edit.was.as_ref();
        let corrected = was.filter(|_| !undo);
        Ok(KeepNote {
            project: unsaved.project.clone(),
            note: corrected.map(|note| note.id.clone()),
            expected_revision: corrected.map(|note| note.revision),
            draft,
            undo,
            from_agent: undo && was.is_some_and(|note| note.from_agent),
        })
    }

    pub(super) fn changed_elsewhere(&mut self, id: &str, now: Option<&ProjectNote>) -> bool {
        let form = self.form_at().filter(|&at| self.0[at].edit.corrects(id));
        if let Some(at) = form {
            let unsaved = &mut self.0[at];
            unsaved.sent = None;
            unsaved.edit.was = now.cloned();
            unsaved.edit.conflict = true;
        }
        form.is_some()
    }

    pub(super) fn saved(&mut self, project: &str, note: &ProjectNote, listed: bool) -> Option<Settled> {
        let at = self.0.iter().position(|unsaved| {
            unsaved.project == project
                && unsaved.sent.as_ref().is_some_and(|sent| {
                    sent.kind == note.kind && sent.text == note.text && (!listed || sent.source == note.source)
                })
                && unsaved
                    .edit
                    .was
                    .as_ref()
                    .is_none_or(|was| (was.id == note.id) != (unsaved.place == Place::Forgotten))
        })?;
        let unsaved = &mut self.0[at];
        let sent = unsaved.sent.take()?;
        let typed_on = unsaved.edit.draft.clone().checked().as_ref() != Ok(&sent);
        let settled = Settled {
            place: unsaved.place,
            typed_on,
            lost_source: sent.source.is_some() && note.source.is_none(),
        };
        if typed_on {
            let draft = std::mem::take(&mut unsaved.edit.draft);
            unsaved.edit = NoteEdit {
                draft,
                ..NoteEdit::of(note.clone())
            };
        } else {
            self.0.remove(at);
        }
        Some(settled)
    }

    fn card(&self, link: &RequestLink) -> Option<usize> {
        self.0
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
            at.map(|at| self.0.remove(at));
            return at.is_some();
        }
        let at = at.unwrap_or_else(|| {
            let place = Place::Card { refused: false };
            self.add(project, place, NoteEdit::new(suggested.clone()));
            self.0.len() - 1
        });
        let card = &mut self.0[at];
        let changed = card.edit.draft != draft;
        card.asked = Some(link);
        card.edit.draft = draft;
        changed
    }

    pub(crate) fn revised(&self, link: &RequestLink) -> Option<&NoteDraft> {
        self.card(link).map(|at| &self.0[at].edit.draft)
    }

    pub(in crate::agent::controller) fn answered(&mut self, link: &RequestLink, note: Option<&NoteDraft>) {
        if let Some(at) = self.card(link) {
            self.0[at].sent = note.cloned();
            self.0[at].place = Place::Card {
                refused: note.is_none(),
            };
        }
    }

    pub(crate) fn kept_from(&self, request: &str) -> bool {
        self.0.iter().any(|unsaved| {
            unsaved.place == Place::Left && unsaved.asked.as_ref().is_some_and(|link| link.request == request)
        })
    }

    fn end_cards(&mut self, ended: impl Fn(&RequestLink) -> bool) {
        for at in (0..self.0.len()).rev() {
            let unsaved = &self.0[at];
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
    use crowbar_protocol::lever::{FindNotes, FoundNotes};
    use proptest::prelude::*;
    use std::collections::VecDeque;

    const BOOK: &str = "book";

    #[derive(Clone, Debug)]
    enum Step {
        Open,
        Close,
        Write,
        Edit(usize),
        Forget(usize),
        Type(Option<usize>),
        Save,
        Cancel,
        Undo,
        Resume,
        Card,
        AnswerCard(bool),
        CardEnds(bool),
        Reply,
        Fail,
        Disconnect,
        Elsewhere(usize, bool),
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            4 => Just(Step::Open),
            2 => Just(Step::Close),
            2 => Just(Step::Write),
            3 => (0..4_usize).prop_map(Step::Edit),
            2 => (0..4_usize).prop_map(Step::Forget),
            8 => prop::option::weighted(0.3, 0..4_usize).prop_map(Step::Type),
            5 => Just(Step::Save),
            2 => Just(Step::Cancel),
            3 => Just(Step::Undo),
            2 => Just(Step::Resume),
            3 => Just(Step::Card),
            2 => any::<bool>().prop_map(Step::AnswerCard),
            2 => any::<bool>().prop_map(Step::CardEnds),
            16 => Just(Step::Reply),
            2 => Just(Step::Fail),
            1 => Just(Step::Disconnect),
            2 => (0..4_usize, any::<bool>()).prop_map(|(at, gone)| Step::Elsewhere(at, gone)),
        ]
    }

    enum Sent {
        Note(NotesCommand),
        Card(Option<NoteDraft>),
    }

    #[derive(Default)]
    struct World {
        panel: Option<NotesPanel>,
        drafts: NoteDrafts,
        lever: Vec<ProjectNote>,
        ever: Vec<(String, String)>,
        sent: VecDeque<Sent>,
        words: Vec<(String, Option<String>)>,
        written: usize,
        card: Option<usize>,
        cards: usize,
    }

    impl World {
        fn text(&mut self) -> String {
            self.written += 1;
            format!("text {}", self.written)
        }

        fn note(&mut self, id: String, draft: &NoteDraft, revision: u64) -> ProjectNote {
            self.ever.push((id.clone(), draft.text.clone()));
            ProjectNote {
                id,
                kind: draft.kind,
                text: draft.text.clone(),
                source: draft.source.clone(),
                source_unavailable: false,
                from_agent: false,
                created: 1,
                updated: 1,
                revision,
            }
        }

        fn queue(&mut self, effects: Vec<AgentEffect>) {
            for effect in effects {
                if let AgentEffect::SendLeverCommand(AgentCommand::Notes(command)) = effect {
                    if let NotesCommand::Keep(request) = &command {
                        self.belongs(request);
                    }
                    self.sent.push_back(Sent::Note(command));
                }
            }
        }

        fn was(&self, id: &str, text: &str) -> bool {
            self.ever.iter().any(|(note, said)| note == id && said == text)
        }

        fn belongs(&mut self, request: &KeepNote) {
            let word = self.words.iter().position(|(word, _)| *word == request.draft.text);
            match (word, &request.note) {
                (Some(at), None) => self.words[at].1 = None,
                (Some(at), Some(id)) => {
                    let (word, corrects) = &self.words[at];
                    let its_own = corrects.as_ref().is_none_or(|corrects| corrects == id);
                    assert!(its_own || self.was(id, word), "{word} replaces {id}");
                }
                (None, _) => {}
            }
        }

        fn refuse(&mut self) {
            let mut effects = Vec::new();
            if let Some(panel) = self.panel.as_mut().filter(|panel| panel.waits()) {
                panel.refused("No.".into(), &mut effects);
            }
            self.queue(effects);
        }

        fn act(&mut self, action: NoteAction) {
            let mut effects = Vec::new();
            if let Some(panel) = &mut self.panel
                && matches!(panel.act(action, &mut self.drafts, true, &mut effects), Turned::Left)
            {
                self.close();
            }
            self.queue(effects);
        }

        fn hear(&mut self, event: NotesEvent) {
            let mut effects = Vec::new();
            match (&mut self.panel, &event) {
                (Some(panel), _) => panel.hear(event, &mut self.drafts, &mut effects),
                (None, NotesEvent::Kept { project, note }) => {
                    self.drafts.saved(project, note, false);
                }
                _ => {}
            }
            self.queue(effects);
        }

        fn close(&mut self) {
            self.drafts.put_away();
            self.panel = None;
        }

        fn typed(&mut self, old: &str, corrects: Option<String>, repeats: Option<usize>) -> String {
            let repeated = repeats.and_then(|at| Some(self.lever.get(at)?.text.clone()));
            let text = repeated
                .filter(|text| self.words.iter().all(|(word, _)| word != text))
                .filter(|text| self.drafts.0.iter().all(|unsaved| unsaved.edit.draft.text != *text))
                .unwrap_or_else(|| self.text());
            self.words.retain(|(word, _)| word != old);
            self.words.push((text.clone(), corrects));
            text
        }

        fn link(&self) -> Option<RequestLink> {
            self.card.map(|card| RequestLink {
                thread: "t-1".into(),
                turn: 1,
                request: format!("r-{card}"),
                share: false,
            })
        }

        fn end_card(&mut self) {
            if let Some(link) = self.link() {
                self.drafts.end_cards(|ended| *ended == link);
                self.card = None;
            }
        }

        fn add(&mut self, draft: &NoteDraft) -> ProjectNote {
            if let Some(same) = self.lever.iter().find(|note| note.draft() == *draft) {
                return same.clone();
            }
            let id = format!("n-{}", self.ever.len());
            let note = self.note(id, draft, 1);
            self.lever.insert(0, note.clone());
            note
        }

        fn answer(&mut self, sent: Sent) {
            let project = || BOOK.to_owned();
            let changed = |id: &str, now: Option<ProjectNote>| NotesEvent::Changed {
                project: project(),
                note: id.to_owned(),
                now,
            };
            let mut stale = true;
            match sent {
                Sent::Card(note) => {
                    let Some(_) = self.card else { return };
                    let kept = note.map(|draft| self.add(&draft));
                    self.end_card();
                    if let Some(note) = kept {
                        self.hear(NotesEvent::Kept {
                            project: project(),
                            note,
                        });
                    }
                }
                Sent::Note(NotesCommand::Find(FindNotes { search, kind, .. })) => {
                    stale = false;
                    self.hear(NotesEvent::Found(FoundNotes {
                        project: project(),
                        name: "Book".into(),
                        search,
                        kind,
                        notes: self.lever.clone(),
                        total: self.lever.len(),
                    }));
                }
                Sent::Note(NotesCommand::Forget(request)) => {
                    let now = self.lever.iter().find(|note| note.id == request.note).cloned();
                    if now
                        .as_ref()
                        .is_some_and(|now| now.revision == request.expected_revision)
                    {
                        self.lever.retain(|note| note.id != request.note);
                    } else {
                        stale = false;
                        self.hear(changed(&request.note, now));
                    }
                }
                Sent::Note(NotesCommand::Keep(request)) => {
                    let note = match &request.note {
                        None => self.add(&request.draft),
                        Some(id) => {
                            let at = self.lever.iter().position(|note| note.id == *id);
                            let fresh = at.filter(|&at| Some(self.lever[at].revision) == request.expected_revision);
                            let Some(at) = fresh else {
                                let now = at.map(|at| self.lever[at].clone());
                                return self.hear(changed(id, now));
                            };
                            let same = self.lever.iter().find(|note| note.draft() == request.draft).cloned();
                            if same.as_ref().is_some_and(|same| same.id != *id) {
                                return self.refuse();
                            }
                            same.unwrap_or_else(|| {
                                let note = self.note(id.clone(), &request.draft, self.lever[at].revision + 1);
                                self.lever[at] = note.clone();
                                note
                            })
                        }
                    };
                    self.hear(NotesEvent::Kept {
                        project: project(),
                        note,
                    });
                }
            }
            if stale {
                self.hear(NotesEvent::Stale(project()));
            }
        }

        fn take(&mut self, step: Step) {
            let listed = |world: &Self, at: usize| {
                let notes = world.panel.as_ref().map_or(&[][..], NotesPanel::notes);
                notes.get(at).map(|note| note.id.clone())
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
                Step::Write => self.act(NoteAction::Write),
                Step::Edit(at) => {
                    if let Some(id) = listed(self, at) {
                        self.act(NoteAction::Edit(id));
                    }
                }
                Step::Forget(at) => {
                    if let Some(id) = listed(self, at).filter(|_| self.drafts.form().is_none()) {
                        self.act(NoteAction::Forget(id));
                    }
                }
                Step::Type(repeats) => {
                    if let Some(edit) = self.drafts.form().cloned() {
                        let text = self.typed(&edit.draft.text, edit.was.map(|was| was.id), repeats);
                        self.act(NoteAction::Typed(NoteDraft { text, ..edit.draft }));
                    }
                }
                Step::Save => self.act(NoteAction::Save),
                Step::Cancel => self.act(NoteAction::Cancel),
                Step::Undo => self.act(NoteAction::Undo),
                Step::Resume => self.act(NoteAction::Resume),
                Step::Card => {
                    let link = self.link().unwrap_or_else(|| {
                        self.cards += 1;
                        self.card = Some(self.cards);
                        self.link().unwrap()
                    });
                    let old = self.drafts.revised(&link).cloned().unwrap_or_default();
                    let text = self.typed(&old.text, None, None);
                    let draft = NoteDraft { text, ..old };
                    self.drafts.typed_in_card(BOOK, link, &NoteDraft::default(), draft);
                }
                Step::AnswerCard(keep) => {
                    if let Some(link) = self.link() {
                        let note = self.drafts.revised(&link).cloned().filter(|_| keep);
                        self.drafts.answered(&link, note.as_ref());
                        self.sent.push_back(Sent::Card(note));
                    }
                }
                Step::CardEnds(kept) => {
                    if self.card.is_some() && kept {
                        let text = self.text();
                        self.add(&NoteDraft {
                            text,
                            ..NoteDraft::default()
                        });
                    }
                    self.sent.retain(|sent| !matches!(sent, Sent::Card(_)));
                    self.end_card();
                }
                Step::Reply => {
                    if let Some(sent) = self.sent.pop_front() {
                        self.answer(sent);
                    }
                }
                Step::Fail => {
                    if let Some(Sent::Note(_)) = self.sent.front() {
                        self.sent.pop_front();
                        self.refuse();
                    }
                }
                Step::Disconnect => {
                    self.sent.clear();
                    let mut effects = Vec::new();
                    if let Some(panel) = &mut self.panel {
                        panel.disconnected();
                        panel.ask(&mut effects);
                    }
                    self.queue(effects);
                }
                Step::Elsewhere(at, gone) => {
                    if at < self.lever.len() {
                        if gone {
                            self.lever.remove(at);
                        } else {
                            let (id, revision) = (self.lever[at].id.clone(), self.lever[at].revision);
                            let text = self.text();
                            let draft = NoteDraft {
                                text,
                                ..NoteDraft::default()
                            };
                            self.lever[at] = self.note(id, &draft, revision + 1);
                        }
                        self.sent.push_back(Sent::Note(NotesCommand::Find(FindNotes {
                            project: BOOK.into(),
                            ..FindNotes::default()
                        })));
                    }
                }
            }
        }
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(3000))]
        #[test]
        fn typed_words_stay_until_this_person_saves_them_and_reach_only_their_own_note(
            steps in prop::collection::vec(step(), 0..60),
        ) {
            let mut world = World::default();
            for text in ["one", "two", "three"] {
                world.add(&NoteDraft { text: text.into(), ..NoteDraft::default() });
            }
            for step in steps {
                let undo = world.drafts.0.iter().filter(|unsaved| unsaved.place == Place::Discarded).count();
                let undone = matches!(step, Step::Undo | Step::Reply | Step::Disconnect);
                world.take(step);
                for (word, corrects) in &world.words {
                    let held = world.drafts.0.iter().any(|unsaved| unsaved.edit.draft.text == *word);
                    let saved = corrects.as_ref().map_or_else(
                        || world.ever.iter().any(|(_, said)| said == word),
                        |id| world.was(id, word),
                    );
                    prop_assert!(held || saved, "{word} is lost");
                }
                let discarded = world.drafts.0.iter().filter(|unsaved| unsaved.place == Place::Discarded).count();
                prop_assert!(undone || discarded >= undo);
                prop_assert!(discarded == 0 || world.drafts.undo_says(BOOK, &[]).is_some());
                prop_assert!(world.panel.is_some() || world.drafts.form().is_none());
                prop_assert!(world.drafts.0.iter().filter(|unsaved| unsaved.place == Place::Form).count() < 2);
            }
        }
    }
}
