// SPDX-License-Identifier: MIT
use super::{AgentSurface, rows};
use crate::agent::controller::{NoteAction, ThreadAction};
use crate::agent::{AgentIntent, PendingAskSnapshot};
use crate::composer::Composer;
use crate::theme::Palette;
use crowbar_protocol::lever::{
    ForkMessage, ForkPoint, MAX_NOTE_BYTES, MAX_NOTE_SOURCE_BYTES, NoteDraft, NoteKind, NoteSource, ThreadSummary,
};
use crowbar_ui::{TextInput, TextInputEvent};
use gpui::{prelude::*, *};
use std::{cell::Cell, rc::Rc};

pub(super) struct NoteForm {
    pub(super) kind: NoteKind,
    pub(super) text: Entity<Composer>,
    pub(super) source: Entity<TextInput>,
    pub(super) placed: Rc<Cell<Option<(usize, Pixels)>>>,
    pub(super) now: ScrollHandle,
    _text_changed: Subscription,
    _source_changed: Subscription,
}

impl NoteForm {
    pub(super) fn new(
        palette: Palette,
        changed: impl Fn(&mut AgentSurface, &mut Context<AgentSurface>) + Copy + 'static,
        cx: &mut Context<AgentSurface>,
    ) -> Self {
        let text = cx.new(|cx| {
            let mut field = Composer::for_note("What should later threads know?", MAX_NOTE_BYTES, cx);
            field.palette = palette;
            field
        });
        let source = cx.new(|cx| {
            let field = TextInput::new("Link or file path", MAX_NOTE_SOURCE_BYTES, cx)
                .with_aria_label("Source")
                .with_submit_cancel_keys(false);
            super::PROJECT_NAME_FIELD.fit(field, palette.to_ui_palette())
        });
        Self {
            kind: NoteKind::default(),
            _text_changed: cx.observe(&text, move |this, _, cx| changed(this, cx)),
            _source_changed: cx.subscribe(&source, move |this, _, event, cx| {
                if *event == TextInputEvent::Changed {
                    changed(this, cx);
                }
            }),
            text,
            source,
            placed: Rc::default(),
            now: ScrollHandle::new(),
        }
    }

    pub(super) fn suggested(palette: Palette, draft: &NoteDraft, cx: &mut Context<AgentSurface>) -> Self {
        let mut form = Self::new(palette, AgentSurface::suggestion_typed, cx);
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
    }

    pub(super) fn draft(&self, cx: &App) -> NoteDraft {
        let source = self.source.read(cx).text();
        NoteDraft {
            kind: self.kind,
            text: self.text.read(cx).text(),
            source: (!source.is_empty()).then(|| source.to_owned()),
        }
    }

    pub(super) fn set_palette(&self, palette: Palette, cx: &mut App) {
        self.text.update(cx, |field, _| field.palette = palette);
        self.source
            .update(cx, |field, _| field.set_palette(palette.to_ui_palette()));
    }

    fn takes_enter(&self, window: &Window, cx: &App) -> bool {
        self.text.focus_handle(cx).is_focused(window)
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

fn plain_enter(event: &KeyDownEvent) -> bool {
    event.keystroke.key == "enter" && !event.keystroke.modifiers.modified()
}

fn confirms(event: &KeyDownEvent) -> bool {
    let modifiers = &event.keystroke.modifiers;
    event.keystroke.key == "enter"
        && modifiers.control
        && !(modifiers.shift || modifiers.alt || modifiers.platform)
        && !event.is_held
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
        let editing = self.editing_note(cx);
        let plain = !event.keystroke.modifiers.modified();
        match event.keystroke.key.as_str() {
            "enter" if editing && confirms(event) => self.note(NoteAction::Save, window, cx),
            "enter" if editing && plain_enter(event) && self.note_form().takes_enter(window, cx) => {
                let field = self.note_form().text.clone();
                field.update(cx, Composer::insert_newline);
            }
            "enter" if editing && plain && !event.is_held => self.note(NoteAction::Save, window, cx),
            "pageup" | "pagedown" if plain => return self.scroll_notes(&event.keystroke.key, cx),
            "up" | "down" if !editing && plain => {
                let up = event.keystroke.key == "up";
                self.note(NoteAction::Step { up }, window, cx);
            }
            "enter" if !editing && plain && !event.is_held => {
                if let Some(id) = self.selected_note(cx) {
                    self.note(NoteAction::Edit(id), window, cx);
                }
            }
            "z" if !editing && event.keystroke.modifiers == Modifiers::control() && !event.is_held => {
                self.note(NoteAction::Undo, window, cx);
            }
            _ => return false,
        }
        true
    }

    pub(super) fn dismiss_note(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.editing_note(cx) && self.note_form().takes_enter(window, cx) {
            self.project_back(window, cx);
            return true;
        }
        let suggested = self.decision_focus().and_then(|focus| {
            let form = focus.note.as_ref()?;
            form.takes_enter(window, cx).then(|| focus.shown.clone())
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
            Some(NoteSource::File(path)) => self.open_note_file(project, path, window, cx),
            None => {}
        }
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
        let writing = form.takes_enter(window, cx);
        let naming = form.source.focus_handle(cx).is_focused(window) && !form.source.read(cx).is_composing();
        let shown = focus.shown.clone();
        if confirms(event) || naming && plain_enter(event) && !event.is_held {
            self.answer_suggested_note(&shown, true, window, cx);
        } else if writing && plain_enter(event) {
            let field = form.text.clone();
            field.update(cx, Composer::insert_newline);
        } else if event.keystroke.key == "escape" && !event.keystroke.modifiers.modified() && !event.is_held {
            self.answer_suggested_note(&shown, false, window, cx);
        } else {
            return false;
        }
        true
    }
}
