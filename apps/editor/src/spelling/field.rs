// SPDX-License-Identifier: MIT

use super::scan::{Document, Finding, Scan};
use crate::{Editor, document};
use crowbar_spelling::{IgnoredWords, prose::Prose};
use crowbar_ui::spelling::{Dictionary, EditAction, EditMenu, Editing, MenuHost, Word, WordAt, menu_keys, underline};
use gpui::{prelude::*, *};
use gpui_component::{
    Rope, RopeExt,
    input::{self, EditorState, InputEdit, InputEditsEvent, InputHitArea, TextDecoration, TextDecorationCollection},
};
use std::ops::Range;

#[cfg(test)]
mod tests;

actions!(editor_spelling, [OpenCorrections]);

pub(crate) struct Writing {
    buffer: Entity<EditorState>,
    marks: TextDecorationCollection,
    ignored: IgnoredWords,
    format: Prose,
    dictionary: Option<Dictionary>,
    text: Rope,
    scan: Option<Scan>,
    refresh: bool,
    edits: Vec<InputEdit>,
    task: Option<Task<()>>,
    view: Range<usize>,
    page: Vec<Finding>,
    pending: bool,
    active: Option<usize>,
    menu: Option<EditMenu>,
    target: Option<WordAt>,
    selection: Range<usize>,
    scroll: Point<Pixels>,
    composing: bool,
    _edits: Subscription,
    _movement: Subscription,
}

impl Editor {
    pub(crate) fn start_spelling(&mut self, cx: &mut Context<Self>) {
        if let Some(old) = self.writing.take() {
            old.marks.clear(cx);
        }
        cx.notify();
        let tab = &mut self.tabs[self.active];
        let Some(format) = document::prose(tab.path()).filter(|_| !tab.preview) else {
            return;
        };
        let buffer = tab.buffer.clone();
        let marks = tab
            .marks
            .get_or_insert_with(|| buffer.update(cx, |s, cx| s.create_decorations_collection(vec![], cx)))
            .clone();
        let edits = cx.subscribe(&buffer, |editor, buffer, event: &InputEditsEvent, cx| {
            if let Some(writing) = &mut editor.writing
                && writing.buffer == buffer
            {
                writing.changed(event, editor.palette, cx);
            }
        });
        let movement = cx.observe(&buffer, |editor, buffer, cx| {
            if let Some(writing) = &mut editor.writing
                && writing.buffer == buffer
            {
                writing.moved(editor.palette, cx);
            }
        });
        let state = buffer.read(cx);
        let mut writing = Writing {
            buffer: buffer.clone(),
            marks,
            ignored: tab.ignored.clone(),
            format,
            dictionary: Dictionary::current(cx),
            text: state.text().clone(),
            scan: None,
            refresh: false,
            edits: vec![],
            task: None,
            view: viewport(state),
            page: Vec::new(),
            pending: true,
            active: None,
            menu: None,
            target: None,
            selection: state.selected_range(),
            scroll: state.scroll_offset(),
            composing: state.is_composing(),
            _edits: edits,
            _movement: movement,
        };
        writing.schedule(cx);
        self.writing = Some(writing);
    }

    pub(crate) fn paint_spelling(&self, cx: &mut App) {
        if let Some(writing) = &self.writing {
            writing.paint(self.palette, cx);
        }
    }

    pub(crate) fn leave_word(&mut self, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            writing.dismiss();
            writing.active = None;
            writing.paint(self.palette, cx);
            cx.notify();
        }
    }
}

fn viewport(state: &EditorState) -> Range<usize> {
    let rows = state.text().lines_len();
    let view = state.visible_row_range().unwrap_or(0..32);
    view.start.min(rows)..view.end.min(rows)
}

impl Writing {
    fn dismiss(&mut self) {
        self.target = None;
        self.menu = None;
    }

    fn changed(&mut self, event: &InputEditsEvent, palette: crowbar_ui::UiPalette, cx: &mut Context<Editor>) {
        self.dismiss();
        let state = self.buffer.read(cx);
        self.selection = state.selected_range();
        self.composing = state.is_composing();
        self.view = viewport(state);
        self.active = event.edits().last().and_then(|(edit, text)| {
            let bytes = edit.new_end_byte - edit.start_byte;
            let typed = bytes <= 4 && (bytes == 0 || text.slice(edit.start_byte..edit.new_end_byte).len_chars() == 1);
            (typed && edit.new_end_byte == state.cursor()).then_some(state.cursor())
        });
        self.text = event
            .edits()
            .last()
            .map_or_else(|| state.text().clone(), |(_, text)| text.clone());
        let stable = event
            .edits()
            .iter()
            .map(|(e, _)| e.start_byte - e.start_position.column)
            .min()
            .unwrap_or(0);
        self.page.truncate(self.page.partition_point(|f| f.range.end <= stable));
        self.pending = true;
        self.paint(palette, cx);
        if self.dictionary.is_some() {
            if !event.edits().is_empty() {
                self.edits.extend(event.edits().iter().map(|(edit, _)| *edit));
            } else {
                self.task = None;
                self.scan = None;
                self.edits.clear();
            }
            self.schedule(cx);
        }
        cx.notify();
    }

    fn moved(&mut self, palette: crowbar_ui::UiPalette, cx: &mut Context<Editor>) {
        let state = self.buffer.read(cx);
        let selection = state.selected_range();
        let scroll = state.scroll_offset();
        let composing = state.is_composing();
        if selection != self.selection
            || scroll != self.scroll
            || self.composing != composing
            || state.search_session().is_active() && self.menu.is_some()
        {
            if self.selection != selection || self.composing != composing {
                self.active = None;
            }
            self.selection = selection;
            self.scroll = scroll;
            let resume = self.composing && !composing;
            self.composing = composing;
            self.dismiss();
            self.paint(palette, cx);
            if self.pending || resume {
                self.schedule(cx);
            }
            cx.notify();
        }
    }

    fn schedule(&mut self, cx: &mut Context<Editor>) {
        if self.task.is_some() || self.composing {
            return;
        }
        let Some(dictionary) = self.dictionary.clone().filter(Dictionary::is_current) else {
            return;
        };
        let text = self.text.clone();
        let ignored = self.ignored.clone();
        let rows = text.lines_len();
        let view = self.view.start.min(rows)..self.view.end.min(rows);
        let refresh = std::mem::take(&mut self.refresh);
        let need_page = self.pending;
        let format = self.format;
        let mut scan = self.scan.take();
        let edits = std::mem::take(&mut self.edits);
        let worker = cx.background_executor().spawn(async move {
            let checker = dictionary.checker().ok()?;
            if let Some(index) = &mut scan
                && edits.into_iter().any(|edit| index.edited(edit).is_none())
            {
                scan = None;
            }
            let mut scan = scan.unwrap_or_else(|| Scan::new(format, rows));
            if refresh {
                scan.refresh();
            }
            let batch = scan.batch(
                Document {
                    text: &text,
                    checker: &checker,
                    ignored: &ignored,
                },
                view.clone(),
                need_page,
            );
            Some((scan, batch, view))
        });
        self.task = Some(cx.spawn(async move |this, cx| {
            let result = worker.await;
            let _ = this.update(cx, |editor, cx| {
                let Some(writing) = &mut editor.writing else { return };
                writing.task = None;
                let Some((scan, batch, view)) = result else {
                    writing.edits.clear();
                    writing.page.clear();
                    writing.pending = false;
                    writing.paint(editor.palette, cx);
                    writing.lookup(cx);
                    cx.notify();
                    return;
                };
                if !writing.dictionary.as_ref().is_some_and(Dictionary::is_current) {
                    return;
                }
                writing.scan = Some(scan);
                if writing.edits.is_empty()
                    && !writing.refresh
                    && view == writing.view
                    && let Some(page) = batch.page
                {
                    writing.page = page;
                    writing.pending = false;
                    writing.paint(editor.palette, cx);
                    writing.lookup(cx);
                    cx.notify();
                }
                if batch.more || writing.pending {
                    writing.schedule(cx);
                }
            });
        }));
    }

    fn visible(&self) -> impl Iterator<Item = &Range<usize>> {
        self.page
            .iter()
            .filter(|f| {
                !f.learned && !self.composing && self.active.is_none_or(|at| !WordAt::Caret(at).matches(&f.range))
            })
            .map(|f| &f.range)
    }

    fn paint(&self, palette: crowbar_ui::UiPalette, cx: &mut App) {
        let style = HighlightStyle {
            underline: Some(underline(palette)),
            ..Default::default()
        };
        self.marks.set(
            self.visible()
                .map(|range| TextDecoration::new(range.clone(), style))
                .collect(),
            cx,
        );
    }
}

impl Writing {
    fn lookup(&mut self, cx: &mut Context<Editor>) {
        let (Some(menu), Some(at)) = (&mut self.menu, self.target) else {
            return;
        };
        if self.pending && self.task.is_some() {
            menu.set_word_pending(true);
            return;
        }
        self.target = None;
        if let Some(hit) = self.page.iter().find(|f| at.matches(&f.range)) {
            let range = hit.range.clone();
            let text = self.text.clone();
            menu.lookup(
                self.ignored.clone(),
                document::remaining_bytes(text.len()),
                move || {
                    Some(Word {
                        text: text.slice(range.clone()).to_string(),
                        range,
                    })
                },
                cx,
            );
        } else {
            menu.set_word_pending(false);
        }
    }

    fn open(&mut self, at: Option<WordAt>, anchor: Point<Pixels>, cx: &mut Context<Editor>) {
        let state = self.buffer.read(cx);
        if !state.is_editable() || state.is_composing() || state.search_session().is_active() {
            return;
        }
        let editing = Editing {
            can_copy: state.is_copyable(),
            can_cut: state.is_copyable(),
            can_paste: Editing::can_paste_text(cx),
            can_select_all: state.text().len() > 0,
        };
        self.menu = Some(EditMenu::new(anchor, editing, cx));
        self.target = at;
        self.lookup(cx);
        cx.notify();
    }

    fn description(&self) -> Option<String> {
        let text = &self.text;
        let words: Vec<_> = self
            .visible()
            .take(5)
            .map(|r| text.slice(r.clone()).to_string())
            .collect();
        (!words.is_empty()).then(|| {
            format!(
                "Check spelling of {}. Press Shift+F10 for corrections.",
                words.join(", ")
            )
        })
    }
}

fn character(state: &EditorState, offset: usize, pos: Point<Pixels>) -> Option<WordAt> {
    let text = state.text();
    let previous = text.floor_char_boundary(offset.saturating_sub(1));
    for start in [offset, previous] {
        if let Some(c) = text.char_at(start) {
            let end = start + c.len_utf8();
            if state
                .range_to_bounds(&(start..end))
                .is_some_and(|bounds| bounds.contains(&pos))
            {
                return Some(WordAt::Character(start));
            }
        }
    }
    None
}

impl Editor {
    fn spelling_keyboard(&mut self, _: &OpenCorrections, w: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = &mut self.writing else { return };
        let state = writing.buffer.read(cx);
        if !state.focus_handle(cx).is_focused(w) {
            return;
        }
        let at = state.cursor();
        let anchor = state
            .range_to_bounds(&(at..at))
            .map_or_else(|| state.input_bounds().center(), |bounds| bounds.bottom_left());
        writing.open(Some(WordAt::Caret(at)), anchor, cx);
    }

    fn spelling_pointer(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Right {
            return;
        }
        let Some(writing) = &mut self.writing else { return };
        let state = writing.buffer.read(cx);
        if state.is_composing() || state.search_session().is_active() {
            return;
        }
        let Some(hit) = state.hit_test(event.position) else {
            return;
        };
        let InputHitArea::Text { offset, .. } = hit.area else {
            return;
        };
        let at = character(state, offset, event.position);
        let focus = state.focus_handle(cx);
        w.prevent_default();
        cx.stop_propagation();
        w.focus(&focus, cx);
        writing.open(at, event.position, cx);
    }

    fn clipboard_action<A>(&mut self, _: &A, _: &mut Window, cx: &mut Context<Self>) {
        self.dismiss_edit_menu();
        cx.notify();
        cx.propagate();
    }

    pub(crate) fn spelling_area(&self, body: Div, cx: &mut Context<Self>) -> Stateful<Div> {
        let Some(writing) = &self.writing else {
            return body.id("document");
        };
        let buffer = writing.buffer.clone();
        let editor = cx.weak_entity();
        let body = body.on_children_prepainted(move |_, _, cx| {
            let editor = editor.clone();
            let buffer = buffer.clone();
            cx.defer(move |cx| {
                let _ = editor.update(cx, |editor, cx| {
                    let Some(writing) = &mut editor.writing else { return };
                    if buffer != writing.buffer {
                        return;
                    }
                    let view = viewport(buffer.read(cx));
                    if view != writing.view {
                        writing.view = view;
                        writing.page.clear();
                        writing.pending = true;
                        writing.dismiss();
                        writing.schedule(cx);
                        cx.notify();
                    }
                });
            });
        });
        if self.prompt.is_some() || writing.buffer.read(cx).search_session().is_active() {
            return body.id("document");
        }
        let mut keys = KeyContext::default();
        keys.add("WritingDocument");
        if writing.menu.is_some() {
            keys.add("WritingMenu");
        }
        let body = body
            .key_context(keys)
            .capture_any_mouse_down(cx.listener(Self::spelling_pointer))
            .on_action(cx.listener(Self::spelling_keyboard))
            .when(writing.menu.is_some(), |body| {
                menu_keys(body, cx)
                    .capture_action(cx.listener(Self::clipboard_action::<input::Copy>))
                    .capture_action(cx.listener(Self::clipboard_action::<input::Cut>))
                    .capture_action(cx.listener(Self::clipboard_action::<input::Paste>))
            });
        body.id("document")
            .when_some(writing.description(), |body, description| {
                body.role(Role::Group)
                    .aria_label("Document spelling")
                    .aria_description(description)
            })
    }

    pub(crate) fn spelling_overlay(&self, w: &Window, cx: &Context<Self>) -> Option<Deferred> {
        let menu = self.writing.as_ref()?.menu.as_ref()?;
        Some(menu.overlay(&cx.entity(), self.palette, w))
    }
}

impl MenuHost for Editor {
    fn edit_menu(&mut self) -> Option<&mut EditMenu> {
        self.writing.as_mut()?.menu.as_mut()
    }

    fn dismiss_edit_menu(&mut self) {
        if let Some(writing) = &mut self.writing {
            writing.dismiss();
        }
    }

    fn apply_edit(&mut self, action: EditAction, w: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = &mut self.writing else { return };
        let state = writing.buffer.read(cx);
        if !state.focus_handle(cx).is_focused(w) || state.is_composing() || self.prompt.is_some() {
            return;
        }
        match action {
            EditAction::Replace(word, correction) => {
                let text = state.text();
                if word.range.end > text.len() || text.slice(word.range.clone()) != word.text.as_str() {
                    return;
                }
                let range = text.offset_to_offset_utf16(word.range.start)..text.offset_to_offset_utf16(word.range.end);
                writing.buffer.update(cx, |state, cx| {
                    state.replace_text_in_range(Some(range), &correction, w, cx);
                });
            }
            EditAction::Ignore => {
                writing.page.clear();
                writing.pending = true;
                writing.refresh = true;
                writing.marks.clear(cx);
                writing.schedule(cx);
            }
            EditAction::Cut => w.dispatch_action(Box::new(input::Cut), cx),
            EditAction::Copy => w.dispatch_action(Box::new(input::Copy), cx),
            EditAction::Paste => w.dispatch_action(Box::new(input::Paste), cx),
            EditAction::SelectAll => w.dispatch_action(Box::new(input::SelectAll), cx),
        }
    }
}
