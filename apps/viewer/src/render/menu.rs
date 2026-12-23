// SPDX-License-Identifier: MIT

use super::*;
use crate::app::Document;
use crowbar_ui::{
    component_input::{press_keeps, pressed_character},
    spelling::{EditMenu, MenuCommand, MenuHost},
};
use gpui::Focusable;
use gpui_component::input;

impl Viewer {
    pub(super) fn follow_menu(&mut self, w: &Window, cx: &gpui::App) {
        if let Some(mut menu) = self.menu.take()
            && let Some((_, commands)) = self.menu_commands(w, cx)
        {
            menu.follow(commands);
            self.menu = Some(menu);
        }
    }

    pub(crate) fn offers_menu(&self) -> bool {
        self.document.is_some()
            && !self.busy
            && !self.sheet
            && !self.grid.visible
            && !self.fill.active
            && self.prompt.is_none()
            && self.markup.is_none()
            && self.trim.is_none()
            && self.lightbox.is_none()
    }

    fn in_page_text(&self, w: &Window, cx: &gpui::App) -> bool {
        self.text_page == Some(self.page) && self.text_field.read(cx).focus_handle(cx).is_focused(w)
    }

    pub(crate) fn open_menu(&mut self, _: &OpenMenu, w: &mut Window, cx: &mut Context<Self>) {
        let anchor = if self.in_page_text(w, cx) {
            let panel = self.text_field.read(cx);
            let caret = panel.cursor();
            panel
                .range_to_bounds(&(caret..caret))
                .map_or_else(|| panel.input_bounds().center(), |bounds| bounds.bottom_left())
        } else {
            Bounds::new(Point::default(), w.viewport_size()).center()
        };
        self.show_menu(anchor, w, cx);
    }

    pub(crate) fn shown_pointer(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.offers_menu() {
            self.focus.focus(w, cx);
            self.drag = None;
            self.end_page_selection();
            self.show_menu(event.position, w, cx);
        }
    }

    pub(crate) fn text_pointer(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Right {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        if !self.offers_menu() {
            return;
        }
        self.text_field.update(cx, |field, cx| {
            field.focus(w, cx);
            let Some(input::InputHitArea::Text { offset, .. }) = field.hit_test(event.position).map(|hit| hit.area)
            else {
                return;
            };
            let at = pressed_character(field.text(), offset, |glyph| {
                field
                    .range_to_bounds(glyph)
                    .is_some_and(|b| b.contains(&event.position))
            });
            if !press_keeps(&field.selected_range(), offset, at) {
                let scroll = field.scroll_offset();
                field.set_selected_range(offset..offset, cx);
                field.set_scroll_offset(scroll, cx);
            }
        });
        self.show_menu(event.position, w, cx);
    }

    fn show_menu(&mut self, anchor: Point<Pixels>, w: &Window, cx: &mut Context<Self>) {
        if let Some((name, commands)) = self.menu_commands(w, cx) {
            self.menu = Some(EditMenu::of_commands(name, anchor, commands, cx));
            cx.notify();
        }
    }

    fn menu_commands(&self, w: &Window, cx: &gpui::App) -> Option<(&'static str, Vec<MenuCommand>)> {
        if !self.offers_menu() {
            return None;
        }
        let copy = |label, enabled| MenuCommand::new(label, "Ctrl+C", enabled, CopyImage);
        let (name, mut commands) = match &self.document {
            Some(Document::Image(..)) => ("Picture", vec![copy("Copy image", self.raster.is_some())]),
            Some(Document::Pdf(_)) if self.in_page_text(w, cx) => (
                "Page text",
                vec![
                    MenuCommand::new("Copy", "Ctrl+C", self.panel_selection(cx).is_some(), input::Copy),
                    MenuCommand::new("Select All", "Ctrl+A", true, input::SelectAll),
                ],
            ),
            Some(Document::Pdf(_)) => {
                let words = self.page_layouts.get(&self.page).is_some_and(|page| !page.is_empty());
                let select = MenuCommand::new("Select All", "Ctrl+A", words, SelectAll);
                ("Page", vec![copy("Copy", self.has_selection(cx)), select])
            }
            Some(Document::Media(media)) => {
                let mut commands = vec![MenuCommand::new(media.playback_label(), "", true, TogglePlayback)];
                if media.frame().is_some() {
                    commands.push(copy("Copy frame", true));
                }
                ("Recording", commands)
            }
            None => return None,
        };
        commands.push(MenuCommand::new("Ask Agent", "Ctrl+Shift+A", true, AskAgent));
        Some((name, commands))
    }
}

impl MenuHost for Viewer {
    fn edit_menu(&mut self) -> Option<&mut EditMenu> {
        self.menu.as_mut()
    }

    fn dismiss_edit_menu(&mut self) {
        self.menu = None;
    }
}
