// SPDX-License-Identifier: MIT
use crowbar_ui::{FocusPool, UiPalette};
use gpui::{
    App, Div, ElementId, FocusHandle, KeyDownEvent, Modifiers, ScrollHandle, Stateful, Window, prelude::*, rgb,
};

#[derive(Default)]
pub(crate) struct ControlFocus {
    controls: FocusPool<ElementId>,
    order: Vec<(FocusHandle, Option<usize>)>,
    scroll: ScrollHandle,
    row: Option<usize>,
    next: Option<ElementId>,
}

impl ControlFocus {
    pub(super) fn begin(&mut self) {
        self.order.clear();
        self.row = None;
    }

    pub(super) fn scroll(&mut self) -> &ScrollHandle {
        self.row = Some(0);
        &self.scroll
    }

    pub(super) fn skip_label(&mut self) {
        if let Some(row) = &mut self.row {
            *row += 1;
        }
    }

    pub(super) fn contains_focus(&self, w: &Window) -> bool {
        self.order.iter().any(|(handle, _)| handle.is_focused(w))
    }

    pub(super) fn focus_first(&self, w: &mut Window, cx: &mut App) {
        if let Some((first, row)) = self.order.first() {
            if row.is_some() {
                self.scroll.scroll_to_item(0);
            }
            first.focus(w, cx);
        }
    }

    pub(super) fn prefer(&mut self, id: impl Into<ElementId>) {
        self.next = Some(id.into());
    }

    pub(super) fn settle(&mut self, w: &mut Window, cx: &mut App) {
        let next = self.next.take().and_then(|id| self.controls.get(&id));
        if let Some((handle, row)) = self.order.iter().find(|(handle, _)| Some(handle) == next) {
            if let Some(row) = row {
                self.scroll.scroll_to_item(*row);
            }
            handle.focus(w, cx);
        } else if !self.contains_focus(w) {
            self.focus_first(w, cx);
        }
    }

    pub(super) fn track(
        &mut self,
        id: impl Into<ElementId>,
        button: Stateful<Div>,
        p: UiPalette,
        cx: &mut App,
    ) -> Stateful<Div> {
        let handle = self.controls.handle(id.into(), cx);
        self.order.push((handle.clone(), self.row));
        self.skip_label();
        button
            .track_focus(&handle)
            .focus(|style| style.border_2().border_dashed().border_color(rgb(p.focus)))
    }

    pub(super) fn navigate(&self, event: &KeyDownEvent, w: &mut Window, cx: &mut App) {
        let Some(index) = self.order.iter().position(|(handle, _)| handle.is_focused(w)) else {
            return;
        };
        let key = &event.keystroke;
        let backwards = match (key.key.as_str(), key.modifiers) {
            ("tab" | "down", m) if !m.modified() => false,
            ("up", m) if !m.modified() => true,
            ("tab", m) if m == Modifiers::shift() => true,
            _ => return,
        };
        let offset = if backwards { self.order.len() - 1 } else { 1 };
        let (target, row) = &self.order[(index + offset) % self.order.len()];
        if let Some(row) = row {
            self.scroll.scroll_to_item(*row);
        }
        target.focus(w, cx);
        cx.stop_propagation();
    }
}
