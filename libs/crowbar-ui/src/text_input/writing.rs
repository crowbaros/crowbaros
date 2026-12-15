// SPDX-License-Identifier: MIT

use super::{Copy, Cut, OpenEditing, Paste, SelectAll, TextInput, TextInputEvent};
use crate::{
    TextBuffer,
    spelling::{EditAction, EditMenu, Input, MenuHost, WordAt, Writing, WritingField},
};
use crowbar_spelling::{IgnoredWords, prose::Prose};
use gpui::{App, Context, Deferred, Entity, MouseDownEvent, Pixels, Point, Window, point};

impl TextInput {
    /// Opt in to plain prose for one edit. A new edit has its own history and exceptions.
    pub fn begin_writing(&mut self, cx: &mut Context<Self>) {
        if self.disabled || self.state.is_sensitive() {
            return;
        }
        self.writing
            .get_or_insert_default()
            .enable(&self.state, |_| Some(Prose::Plain), IgnoredWords::default(), cx);
    }

    /// Dismiss choices and release this edit's temporary exceptions and subscriptions.
    pub fn end_writing(&mut self, cx: &mut Context<Self>) {
        if self.writing.take().is_some() {
            cx.notify();
        }
    }

    pub fn has_edit_menu(&self) -> bool {
        self.writing.as_ref().is_some_and(|writing| writing.menu.is_some())
    }

    /// Attach this overlay to the window root while this input is visible.
    pub fn editing_overlay(entity: &Entity<Self>, window: &Window, cx: &App) -> Option<Deferred> {
        let input = entity.read(cx);
        let menu = input.writing.as_ref()?.menu.as_ref()?;
        Some(menu.overlay(entity, input.palette, window))
    }

    pub(super) fn recheck(&mut self, kind: Input, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            writing.changed(&self.state, kind, cx);
        }
    }

    pub(super) fn edited(&mut self, kind: Input, cx: &mut Context<Self>) {
        self.recheck(kind, cx);
        cx.emit(TextInputEvent::Changed);
        cx.notify();
    }

    pub(super) fn moved(&mut self, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            writing.moved();
        }
        cx.notify();
    }

    pub(super) fn history(&mut self, redo: bool, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing
            && writing.undo(&mut self.state, redo, cx)
        {
            cx.emit(TextInputEvent::Changed);
            cx.notify();
        } else {
            cx.propagate();
        }
    }

    pub(super) fn on_right_click(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus_handle, cx);
        let offset = self
            .last_bounds
            .and_then(|bounds| bounds.localize(&event.position))
            .and_then(|local| self.last_layout.as_ref()?.index_for_x(local.x + self.scroll_x));
        self.open_at(offset.map(WordAt::Character), event.position, cx);
    }

    pub(super) fn open_editing(&mut self, _: &OpenEditing, _: &mut Window, cx: &mut Context<Self>) {
        let (Some(bounds), Some(line)) = (self.last_bounds, &self.last_layout) else {
            return;
        };
        let caret = self.state.cursor_offset();
        let x = bounds.left() + line.x_for_index(caret) - self.scroll_x;
        self.open_at(Some(WordAt::Caret(caret)), point(x, bounds.bottom()), cx);
    }

    fn open_at(&mut self, at: Option<WordAt>, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(writing) = &mut self.writing {
            let paste = cx
                .read_from_clipboard()
                .and_then(|item| item.text())
                .is_some_and(|text| !text.is_empty());
            writing.open(&self.state, at, position, paste, cx);
        }
    }
}

impl WritingField for TextInput {
    fn writing(&mut self) -> (&mut Writing, &mut TextBuffer) {
        (self.writing.get_or_insert_default(), &mut self.state)
    }
}

impl MenuHost for TextInput {
    fn edit_menu(&mut self) -> &mut Option<EditMenu> {
        &mut self.writing.get_or_insert_default().menu
    }

    fn apply_edit(&mut self, action: EditAction, window: &mut Window, cx: &mut Context<Self>) {
        let Some(writing) = &mut self.writing else { return };
        match action {
            EditAction::Replace(word, text) => {
                if writing.correct(&mut self.state, word, text, cx) {
                    cx.emit(TextInputEvent::Changed);
                    cx.notify();
                }
            }
            EditAction::Ignore => writing.refresh(&self.state, cx),
            EditAction::Cut => self.cut(&Cut, window, cx),
            EditAction::Copy => self.copy(&Copy, window, cx),
            EditAction::Paste => self.paste(&Paste, window, cx),
            EditAction::SelectAll => self.select_all(&SelectAll, window, cx),
        }
    }
}
