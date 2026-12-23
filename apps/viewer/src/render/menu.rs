// SPDX-License-Identifier: MIT

use super::*;
use crate::app::Document;
use crowbar_ui::spelling::{EditMenu, MenuCommand, MenuHost, menu_keys};
use gpui::{Div, Focusable};
use gpui_component::input;

impl Viewer {
    pub(super) fn menu_keys(root: Div, cx: &mut Context<Self>) -> Div {
        menu_keys(root, cx)
            .capture_action(cx.listener(Self::shortcut_closes_menu::<AskAgent>))
            .capture_action(cx.listener(Self::shortcut_closes_menu::<CopyImage>))
            .capture_action(cx.listener(Self::shortcut_closes_menu::<SelectAll>))
            .capture_action(cx.listener(Self::shortcut_closes_menu::<input::Copy>))
            .capture_action(cx.listener(Self::shortcut_closes_menu::<input::SelectAll>))
    }

    fn shortcut_closes_menu<A>(&mut self, _: &A, _: &mut Window, cx: &mut Context<Self>) {
        self.menu = None;
        cx.notify();
        cx.propagate();
    }

    pub(super) fn follow_playback(&mut self) {
        if let (Some(menu), Some(Document::Media(media))) = (&mut self.menu, &self.document) {
            menu.relabel(&TogglePlayback, media.playback_label());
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

    pub(crate) fn open_menu(&mut self, _: &OpenMenu, w: &mut Window, cx: &mut Context<Self>) {
        let panel = self.text_field.read(cx);
        if panel.focus_handle(cx).is_focused(w) {
            let caret = panel.cursor();
            let anchor = panel
                .range_to_bounds(&(caret..caret))
                .map_or_else(|| panel.input_bounds().center(), |bounds| bounds.bottom_left());
            self.open_text_menu(anchor, cx);
        } else {
            let middle = Bounds::new(Point::default(), w.viewport_size()).center();
            self.open_shown_menu(middle, cx);
        }
    }

    pub(crate) fn shown_pointer(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.offers_menu() {
            self.focus.focus(w, cx);
            self.drag = None;
            self.end_page_selection();
            self.open_shown_menu(event.position, cx);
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
            let selection = field.selected_range();
            if let Some(hit) = field.hit_test(event.position)
                && let input::InputHitArea::Text { offset, .. } = hit.area
                && !(selection.start..=selection.end).contains(&offset)
            {
                let scroll = field.scroll_offset();
                field.set_selected_range(offset..offset, cx);
                field.set_scroll_offset(scroll, cx);
            }
        });
        self.open_text_menu(event.position, cx);
    }

    fn open_shown_menu(&mut self, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        let (name, commands) = match &self.document {
            Some(Document::Image(..)) => (
                "Picture",
                vec![MenuCommand::new(
                    "Copy image",
                    "Ctrl+C",
                    self.raster.is_some(),
                    CopyImage,
                )],
            ),
            Some(Document::Pdf(_)) => {
                let words = self.page_layouts.get(&self.page).is_some_and(|page| !page.is_empty());
                let selected = self.has_selection(cx);
                (
                    "Page",
                    vec![
                        MenuCommand::new("Copy", "Ctrl+C", selected, CopyImage),
                        MenuCommand::new("Select All", "Ctrl+A", words, SelectAll),
                    ],
                )
            }
            Some(Document::Media(media)) => {
                let mut commands = vec![MenuCommand::new(media.playback_label(), "", true, TogglePlayback)];
                if media.frame().is_some() {
                    commands.push(MenuCommand::new("Copy frame", "Ctrl+C", true, CopyImage));
                }
                ("Recording", commands)
            }
            None => return,
        };
        self.show_menu(name, anchor, commands, cx);
    }

    fn open_text_menu(&mut self, anchor: Point<Pixels>, cx: &mut Context<Self>) {
        let selected = self.panel_selection(cx).is_some();
        let commands = vec![
            MenuCommand::new("Copy", "Ctrl+C", selected, input::Copy),
            MenuCommand::new("Select All", "Ctrl+A", true, input::SelectAll),
        ];
        self.show_menu("Page text", anchor, commands, cx);
    }

    fn show_menu(
        &mut self,
        name: &'static str,
        anchor: Point<Pixels>,
        commands: Vec<MenuCommand>,
        cx: &mut Context<Self>,
    ) {
        if self.offers_menu() {
            let ask = MenuCommand::new("Ask Agent", "Ctrl+Shift+A", true, AskAgent);
            self.menu = Some(EditMenu::of_commands(name, anchor, commands, cx).command(ask));
            cx.notify();
        }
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
