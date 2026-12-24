// SPDX-License-Identifier: MIT
use super::{AgentSurface, rows};
use crate::agent::controller::{NoteAction, ThreadAction};
use crate::agent::{AgentIntent, PendingAskSnapshot};
use crate::composer::Composer;
use crate::theme::Palette;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, MAX_NOTE_BYTES, MAX_NOTE_SOURCE_BYTES, NoteDraft, NoteKind, NoteSource, ThreadSummary,
};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Shape {
    pub(super) window: Size<Pixels>,
    pub(super) width: Pixels,
    pub(super) line: Pixels,
}

#[derive(Clone, Copy, Debug, Default)]
pub(super) struct Seen {
    shape: Shape,
    height: Pixels,
    bottom: Pixels,
    to: Pixels,
    all: bool,
}

impl Seen {
    pub(super) fn all(self) -> bool {
        self.all
    }

    pub(super) fn look(mut self, shape: Shape, height: Pixels, top: Pixels, bottom: Pixels) -> Self {
        if self.shape != shape {
            self = Self::default();
        } else if self.height != height {
            self.to = self.to.min(self.bottom);
        }
        self.shape = shape;
        self.height = height;
        self.bottom = bottom;
        if top <= self.to {
            self.to = self.to.max(bottom);
        }
        self.all |= self.to + px(0.5) >= height;
        self
    }
}

pub(super) enum Pressed {
    Keep,
    NewLine,
}

pub(super) struct NoteForm {
    pub(super) kind: NoteKind,
    pub(super) text: Entity<Composer>,
    pub(super) source: Entity<Composer>,
    pub(super) placed: Rc<Cell<Option<(usize, Pixels)>>>,
    pub(super) now: ScrollHandle,
    pub(super) scroll: ScrollHandle,
    pub(super) seen: Rc<Cell<Seen>>,
    _changed: [Subscription; 2],
}

impl NoteForm {
    pub(super) fn new(
        palette: Palette,
        scroll: ScrollHandle,
        changed: impl Fn(&mut AgentSurface, &mut Context<AgentSurface>) + Copy + 'static,
        cx: &mut Context<AgentSurface>,
    ) -> Self {
        let mut field = |label, placeholder, max| {
            cx.new(|cx| {
                let mut field = Composer::for_note(label, placeholder, max, scroll.clone(), cx);
                field.palette = palette;
                field
            })
        };
        let text = field("Note", "What should later threads know?", MAX_NOTE_BYTES);
        let source = field("Source", "Link or file path", MAX_NOTE_SOURCE_BYTES);
        Self {
            kind: NoteKind::default(),
            _changed: [&text, &source].map(|field| cx.observe(field, move |this, _, cx| changed(this, cx))),
            text,
            source,
            placed: Rc::default(),
            now: ScrollHandle::new(),
            scroll,
            seen: Rc::default(),
        }
    }

    pub(super) fn suggested(palette: Palette, draft: &NoteDraft, cx: &mut Context<AgentSurface>) -> Self {
        let mut form = Self::new(palette, ScrollHandle::new(), AgentSurface::suggestion_typed, cx);
        form.fill(draft, cx);
        form
    }

    pub(super) fn fill(&mut self, draft: &NoteDraft, cx: &mut App) {
        self.kind = draft.kind;
        self.now.set_offset(Point::default());
        self.text
            .update(cx, |field, cx| field.begin_note(draft.text.clone(), cx));
        let source = draft.source.clone().unwrap_or_default();
        self.source.update(cx, |field, cx| field.set_text(source, cx));
        self.seen.take();
    }

    pub(super) fn draft(&self, cx: &App) -> NoteDraft {
        let source = self.source.read(cx).text();
        NoteDraft {
            kind: self.kind,
            text: self.text.read(cx).text(),
            source: (!source.is_empty()).then_some(source),
        }
    }

    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        for field in [&self.text, &self.source] {
            field.update(cx, |field, _| field.palette = palette);
        }
    }

    fn writing(&self, window: &Window, cx: &App) -> bool {
        self.text.focus_handle(cx).is_focused(window)
    }

    fn holds_keyboard(&self, window: &Window, cx: &App) -> bool {
        self.writing(window, cx) || self.source.focus_handle(cx).is_focused(window)
    }

    fn pressed(&self, event: &KeyDownEvent, window: &Window, cx: &App) -> Option<Pressed> {
        let composing = [&self.text, &self.source]
            .iter()
            .any(|field| field.read(cx).is_composing());
        let Keystroke { key, modifiers, .. } = &event.keystroke;
        if key != "enter" || composing {
            return None;
        }
        if *modifiers == Modifiers::control() {
            return (!event.is_held).then_some(Pressed::Keep);
        }
        if modifiers.modified() || !self.holds_keyboard(window, cx) {
            return None;
        }
        if self.writing(window, cx) {
            return Some(Pressed::NewLine);
        }
        (!event.is_held).then_some(Pressed::Keep)
    }

    pub(super) fn read_on(&self) {
        let again = px(24.).min(self.scroll.bounds().size.height / 2.);
        let top = (self.seen.get().to - again).clamp(px(0.), self.scroll.max_offset().y);
        self.scroll.set_offset(point(px(0.), -top));
    }
}

fn message_name(point: ForkPoint) -> String {
    match point.message {
        ForkMessage::Reply => format!("Reply {}", point.turn),
        ForkMessage::Message | ForkMessage::Steer(_) => format!("Message {}", point.turn),
    }
}

pub(super) fn source_name(source: &str, threads: &[ThreadSummary]) -> String {
    match NoteSource::parse(source) {
        Some(NoteSource::Passage(thread, point)) => {
            let row = threads.iter().find(|row| row.thread == thread);
            let title = row.map_or_else(|| "a thread".into(), |row| rows::row_title_or_untitled(&row.title));
            format!("{} in {title}", message_name(point))
        }
        _ => source.to_owned(),
    }
}

impl AgentSurface {
    pub(super) fn note(&mut self, action: NoteAction, window: &mut Window, cx: &mut Context<Self>) {
        self.action(ThreadAction::Note(action), window, cx);
    }

    pub(super) fn pick_note_kind(&mut self, kind: NoteKind, cx: &mut Context<Self>) {
        self.note_form_mut().kind = kind;
        self.note_typed(cx);
    }

    pub(super) fn pick_suggested_kind(&mut self, kind: NoteKind, cx: &mut Context<Self>) {
        if let Some(form) = self.suggested_note_mut() {
            form.kind = kind;
            self.suggestion_typed(cx);
        }
    }

    fn suggestion_typed(&mut self, cx: &mut Context<Self>) {
        let revised = self
            .decision_focus()
            .and_then(|focus| Some((focus.shown.link.clone(), focus.note.as_ref()?.draft(cx))));
        if let Some((link, draft)) = revised {
            let action = NoteAction::Revise(link, draft);
            self.update_project_field(AgentIntent::Action(ThreadAction::Note(action)), cx);
        }
        cx.notify();
    }

    pub(super) fn notes_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let key = event.keystroke.key.as_str();
        let plain = !event.keystroke.modifiers.modified();
        if plain && matches!(key, "pageup" | "pagedown") {
            return self.scroll_notes(key, cx);
        }
        if self.editing_note(cx) {
            match self.note_form().pressed(event, window, cx) {
                Some(Pressed::Keep) if self.unread_note(cx) => self.read_note(window, cx),
                Some(Pressed::Keep) => self.note(NoteAction::Save, window, cx),
                Some(Pressed::NewLine) => {
                    let field = self.note_form().text.clone();
                    field.update(cx, Composer::insert_newline);
                }
                None => return false,
            }
            return true;
        }
        if self.composing_search(cx) {
            return false;
        }
        match key {
            "up" | "down" if plain => self.note(NoteAction::Step { up: key == "up" }, window, cx),
            "enter" if plain && !event.is_held => {
                if let Some(id) = self.selected_note(cx) {
                    self.note(NoteAction::Edit(id), window, cx);
                }
            }
            "z" if event.keystroke.modifiers == Modifiers::control() && !event.is_held => {
                self.note(NoteAction::Undo, window, cx);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn dismiss_note(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing_note(cx) && self.note_form().holds_keyboard(window, cx) {
            self.project_back(window, cx);
            return true;
        }
        let suggested = self.decision_focus().and_then(|focus| {
            let form = focus.note.as_ref()?;
            form.holds_keyboard(window, cx).then(|| focus.shown.clone())
        });
        let Some(shown) = suggested else {
            return false;
        };
        self.answer_suggested_note(&shown, false, window, cx);
        true
    }

    pub(super) fn keep_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((text, source)) = self.selected_passage(cx) else {
            return;
        };
        self.clear_text_selection(cx);
        self.note(NoteAction::KeepText { text, source }, window, cx);
    }

    pub(super) fn open_note_source(
        &mut self,
        project: &str,
        source: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match NoteSource::parse(source) {
            Some(NoteSource::Passage(thread, point)) => {
                self.action(ThreadAction::CancelMakeProject, window, cx);
                self.open_thread_link(thread.to_owned(), Some(point), window, cx);
            }
            Some(NoteSource::Web(url)) => self.open_web_link(url.to_owned(), cx),
            Some(NoteSource::File(path)) => self.open_note_file(project, path, cx),
            None => {}
        }
    }

    fn unread_note(&self, cx: &App) -> bool {
        !self.note_form().seen.get().all() && self.note_must_be_read(cx)
    }

    pub(super) fn read_suggested_note(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(focus) = self.decision_focus() else { return };
        if let Some(form) = &focus.note {
            form.read_on();
        }
        window.focus(&focus.heading.clone(), cx);
        cx.notify();
    }

    pub(super) fn answer_suggested_note(
        &mut self,
        shown: &PendingAskSnapshot,
        keep: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(focus) = self.decision_focus() else { return };
        if !focus.ready()
            || !focus.shown.same_request(shown)
            || !self
                .answering_ask(&shown.link.thread, cx)
                .is_some_and(|live| !live.collapsed && shown.same_request(&live))
        {
            return;
        }
        let Some(form) = &focus.note else { return };
        let note = if keep {
            if !form.seen.get().all() {
                form.read_on();
                cx.notify();
                return;
            }
            let Ok(draft) = form.draft(cx).checked() else { return };
            Some(draft)
        } else {
            None
        };
        let request = shown.link.request.clone();
        self.dispatch_intent(AgentIntent::AnswerNote { request, note }, window, cx);
        self.focus_composer(window, cx);
    }

    pub(super) fn suggested_note_key(
        &mut self,
        event: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let Some(focus) = self.decision_focus() else {
            return false;
        };
        let Some(form) = focus.note.as_ref().filter(|_| !focus.shown.collapsed) else {
            return false;
        };
        if !focus.panel.contains_focused(window, cx) {
            return false;
        }
        let shown = focus.shown.clone();
        match form.pressed(event, window, cx) {
            Some(Pressed::Keep) => self.answer_suggested_note(&shown, true, window, cx),
            Some(Pressed::NewLine) => {
                let field = form.text.clone();
                field.update(cx, Composer::insert_newline);
            }
            None if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() && !event.is_held => {
                self.answer_suggested_note(&shown, false, window, cx);
            }
            None => return false,
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::{Seen, Shape};
    use gpui::px;
    use proptest::prelude::*;

    #[derive(Clone, Copy, Debug)]
    enum Step {
        Scroll(usize),
        Edit { from: usize, less: usize, more: usize },
        Resize { view: usize, reflow: Option<usize> },
    }

    fn step() -> impl Strategy<Value = Step> {
        prop_oneof![
            4 => (0..200_usize).prop_map(Step::Scroll),
            2 => (0..60_usize, 0..40_usize, 0..40_usize)
                .prop_map(|(from, less, more)| Step::Edit { from, less, more }),
            1 => (5..60_usize, prop::option::of(1..200_usize))
                .prop_map(|(view, reflow)| Step::Resize { view, reflow }),
        ]
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(2000))]
        #[test]
        fn a_note_counts_as_seen_only_when_every_line_of_it_was_in_view(
            lines in 1..200_usize,
            steps in prop::collection::vec(step(), 0..40),
        ) {
            let mut seen = Seen::default();
            let shape = |width| Shape { width: px(width), ..Shape::default() };
            let (mut unseen, mut view, mut top, mut width) = (vec![true; lines], 30, 0, 0.);
            for step in std::iter::once(Step::Scroll(0)).chain(steps) {
                match step {
                    Step::Scroll(to) => top = to,
                    Step::Edit { from, less, more } => {
                        let from = (top + from % view).min(unseen.len());
                        let to = (from + less).min(top + view).min(unseen.len()).max(from);
                        unseen.splice(from..to, vec![false; more]);
                        if unseen.is_empty() {
                            unseen.push(false);
                        }
                    }
                    Step::Resize { view: tall, reflow } => {
                        view = tall;
                        width += 1.;
                        if let Some(lines) = reflow {
                            unseen = vec![true; lines];
                        }
                    }
                }
                top = top.min(unseen.len().saturating_sub(view));
                let bottom = (top + view).min(unseen.len());
                unseen[top..bottom].fill(false);
                seen = seen.look(shape(width), px(unseen.len() as f32), px(top as f32), px(bottom as f32));
                prop_assert!(!seen.all() || !unseen.contains(&true), "{:?}", seen);
            }
            for top in (0..unseen.len()).step_by(view) {
                let bottom = (top + view).min(unseen.len());
                seen = seen.look(shape(width), px(unseen.len() as f32), px(top as f32), px(bottom as f32));
            }
            prop_assert!(seen.all());
        }
    }
}
