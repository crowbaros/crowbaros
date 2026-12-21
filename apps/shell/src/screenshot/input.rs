// SPDX-License-Identifier: MIT
use crowbar_markup::{Canvas, Point as Pt, Redaction, Shape};
use crowbar_ui::TextInput;
use gpui::{prelude::*, *};

use super::{
    Output, Overlay, Screen, Sheet,
    choose::asks_agent,
    editor::{LabelInput, Tool, ToolStyle, canvas, color_for_key, step_size},
    menu::{Choice, EditMenu},
};
use crate::{
    capture::PixelRect,
    capture_ui::{Shortcuts, asks_for_help, navigate, position, window_size},
    model::{Model, Popover},
    picker::{Event, Host, Picker},
    theme::Palette,
    ui::display_palette,
};

pub(super) fn sample(preview: &RenderImage, crop: PixelRect, at: Pt) -> Option<u32> {
    if preview.size(0) != size(crop.width.into(), crop.height.into()) {
        return None;
    }
    crop.sample_bgra(preview.as_bytes(0)?, at)
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Choose(Tool),
    Variant(ToolStyle),
    Color(u32),
    Size(bool),
    Undo,
    Redo,
    Delete,
    Duplicate,
    InsertBand,
    Nudge(Pt, bool),
    WheelSize(bool),
    Zoom(f32),
    Fit,
    Export(Output),
}

impl Host for Overlay {
    fn model(&self) -> &Entity<Model> {
        &self.model
    }

    fn picker(&mut self) -> Option<&mut Picker> {
        match &mut self.screen {
            Screen::Pick(picker) => Some(picker),
            Screen::Edit(_) => None,
        }
    }

    fn ready(&self) -> bool {
        !self.busy && self.sheet.is_none()
    }

    fn picked(&mut self, event: Event, w: &mut Window, cx: &mut Context<Self>) {
        match event {
            Event::Began => self.empty_recall = None,
            Event::Took(selection) => self.capture(selection, w, cx),
            Event::Sampled(color) => {
                if self.active(w, cx) {
                    cx.write_to_clipboard(ClipboardItem::new_string(format!("#{color:06X}")));
                    self.close(w, cx);
                }
            }
            Event::Cancelled => self.close(w, cx),
        }
    }
}

impl Overlay {
    pub(super) fn discard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.busy && self.sheet.is_none() && self.active(w, cx) {
            self.close(w, cx);
            if self.pin.is_none()
                && let Some(previous) = self.previous.take()
            {
                self.model
                    .update(cx, |m, _| m.screenshots.replace_version(&previous.image, &previous));
                super::notice(&self.model, Some(*previous), cx);
            }
        }
    }

    pub(super) fn escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.sheet.is_some() {
            self.close_sheet(w, cx);
            return;
        }
        match &mut self.screen {
            Screen::Pick(_) => {}
            Screen::Edit(editor) => {
                if editor.label.is_some() {
                    self.finish_text(w, cx);
                    return;
                }
                if editor.dragging() {
                    editor.cancel();
                    self.redraw(w, cx);
                    return;
                }
                if editor.selected.take().is_some() {
                    cx.notify();
                    return;
                }
                if self.pin.is_some() {
                    self.action(Action::Export(Output::Pin), w, cx);
                    return;
                }
                if let Some(saved) = &mut self.previous
                    && editor.document.picture == saved.document.picture
                {
                    saved.document = editor.document.clone();
                    self.discard(w, cx);
                    return;
                }
                if editor.document.can_undo() || editor.document.can_redo() {
                    self.action(Action::Export(Output::Draft), w, cx);
                    return;
                }
            }
        }
        self.close(w, cx);
    }

    pub(super) fn enter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &mut self.screen else { return };
        if self.busy || self.sheet.is_some() || editor.dragging() {
            return;
        }
        if editor.label.is_some() {
            self.finish_text(w, cx);
        } else if let Some(index) = editor.selected
            && let Shape::Text { .. } = editor.picture().layers[index].shape
        {
            let start = editor.picture().layers[index].start;
            self.begin_text(start, Some(index), w, cx);
        } else {
            let output = if self.pin.is_some() { Output::Pin } else { Output::Both };
            self.action(Action::Export(output), w, cx);
        }
    }

    pub(super) fn shortcuts(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        match &mut self.screen {
            Screen::Pick(picker) => {
                if !picker.dragging() {
                    self.set_sheet(None);
                }
                if let Screen::Pick(picker) = &mut self.screen {
                    picker.toggle_shortcuts();
                }
            }
            Screen::Edit(editor) if editor.label.is_none() && !editor.dragging() => {
                self.set_sheet(if matches!(self.sheet, Some(Sheet::Shortcuts(_))) {
                    None
                } else {
                    Some(Sheet::Shortcuts(Shortcuts::default()))
                });
            }
            Screen::Edit(_) => {}
        }
        cx.notify();
    }

    pub(super) fn close_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.set_sheet(None);
        if let Screen::Edit(editor) = &self.screen
            && let Some(label) = &editor.label
        {
            w.focus(&label.input.field.focus_handle(cx), cx);
        }
        cx.notify();
    }

    pub(super) fn edit_menu(&mut self, menu: EditMenu, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &self.screen else { return };
        if self.busy
            || self.sheet.is_some()
            || editor.dragging()
            || editor
                .label
                .as_ref()
                .is_some_and(|label| menu != EditMenu::Style || label.input.field.read(cx).is_composing())
        {
            return;
        }
        self.set_sheet(Some(Sheet::Edit {
            menu,
            cursor: menu.start(editor),
            hover: None,
        }));
        w.focus(&self.focus, cx);
        cx.notify();
    }

    fn edit_menu_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(Sheet::Edit { menu, cursor, hover }), Screen::Edit(editor)) = (&mut self.sheet, &self.screen) else {
            return;
        };
        if crowbar_ui::is_activate_key(event) {
            if let Some(choice) = *cursor {
                self.use_choice(choice, w, cx);
            }
            return;
        }
        if !event.is_held
            && !event.keystroke.modifiers.modified()
            && EditMenu::for_key(&event.keystroke.key) == Some(*menu)
        {
            self.close_sheet(w, cx);
            return;
        }
        if !event.is_held
            && let Some(choice) = menu.shortcut(&event.keystroke.key)
        {
            self.use_choice(choice, w, cx);
            return;
        }
        if let Some(next) = navigate(
            &menu.rows(editor),
            *cursor,
            &event.keystroke.key,
            event.keystroke.modifiers.shift,
        ) {
            *hover = None;
            *cursor = Some(next);
            cx.notify();
        }
    }

    pub(super) fn use_choice(&mut self, choice: Choice, w: &mut Window, cx: &mut Context<Self>) {
        let (Some(Sheet::Edit { menu, cursor, hover }), Screen::Edit(editor)) = (&mut self.sheet, &self.screen) else {
            return;
        };
        if self.busy || !menu.rows(editor).iter().any(|row| row.contains(&choice)) {
            return;
        }
        if *menu == EditMenu::Style {
            *hover = None;
            *cursor = Some(choice);
        } else {
            self.set_sheet(None);
        }
        match choice {
            Choice::Tool(tool) => self.action(Action::Choose(tool), w, cx),
            Choice::Fit => self.action(Action::Fit, w, cx),
            Choice::Help => self.shortcuts(cx),
            Choice::Color(color) => self.action(Action::Color(color), w, cx),
            Choice::Size(up) => self.action(Action::Size(up), w, cx),
            Choice::Export(output) => self.action(Action::Export(output), w, cx),
            Choice::Discard => self.discard(w, cx),
        }
    }

    fn sheet_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let text = self.palette(w, cx).text_size();
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.function || mods.platform {
            return;
        }
        match &mut self.sheet {
            Some(Sheet::Edit { .. }) => return self.edit_menu_key(event, w, cx),
            Some(Sheet::Shortcuts(shortcuts)) => {
                if !shortcuts.key(key, text) {
                    return;
                }
            }
            Some(Sheet::Recents(index)) => {
                let count = self.model.read(cx).screenshots.recent().len();
                if count == 0 {
                    return self.close_sheet(w, cx);
                }
                if crowbar_ui::is_activate_key(event) && !event.is_held {
                    let choice = *index;
                    return self.recall(choice, w, cx);
                }
                *index = match key {
                    "home" => 0,
                    "end" => count - 1,
                    "tab" if mods.shift => (*index + count - 1) % count,
                    "left" | "up" => (*index + count - 1) % count,
                    "right" | "down" | "tab" => (*index + 1) % count,
                    _ => return,
                };
            }
            None => return,
        }
        cx.notify();
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if !self.repeat.allows(event) {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" && !modifiers.modified() && !event.is_held {
            self.escape(w, cx);
            cx.stop_propagation();
            return;
        }
        if !matches!(&self.screen, Screen::Edit(e) if e.label.is_some()) && asks_for_help(event) {
            self.shortcuts(cx);
            return;
        }
        if self.sheet.is_some() {
            self.sheet_key(event, w, cx);
            cx.stop_propagation();
            return;
        }
        if modifiers.control
            && !modifiers.shift
            && !modifiers.alt
            && !modifiers.platform
            && key == "p"
            && !event.is_held
            && matches!(self.screen, Screen::Edit(_))
        {
            self.action(Action::Export(Output::Pin), w, cx);
            cx.stop_propagation();
            return;
        }
        if asks_agent(&event.keystroke) && !event.is_held {
            self.action(Action::Export(Output::Ask), w, cx);
            cx.stop_propagation();
            return;
        }
        if key == "enter" && !modifiers.modified() && !event.is_held {
            self.enter(w, cx);
            return;
        }
        match &mut self.screen {
            Screen::Pick(picker) => {
                let plain = !(modifiers.control || modifiers.alt || modifiers.platform || modifiers.function);
                if key == "h" && plain && !event.is_held && !picker.dragging() {
                    if self.model.read(cx).screenshots.recent().is_empty() {
                        self.recall(0, w, cx);
                    } else {
                        self.set_sheet(Some(Sheet::Recents(0)));
                        cx.notify();
                    }
                }
            }
            Screen::Edit(editor) => {
                if editor.label.is_some() || editor.dragging() {
                    return;
                }
                if !event.is_held
                    && !modifiers.modified()
                    && let Some(menu) = EditMenu::for_key(key)
                {
                    self.edit_menu(menu, w, cx);
                    return;
                }
                let step = if modifiers.shift { 10. } else { 1. };
                let action = match key {
                    "z" if modifiers.control && !modifiers.shift => Action::Undo,
                    "y" | "z" if modifiers.control => Action::Redo,
                    "d" if modifiers.alt => Action::Duplicate,
                    "x" if modifiers.control => Action::InsertBand,
                    "c" if modifiers.control && !event.is_held => Action::Export(Output::Copy),
                    "s" if modifiers.control && !modifiers.shift && !event.is_held => Action::Export(Output::Save),
                    "+" | "=" => Action::Zoom(1.25),
                    "-" => Action::Zoom(0.8),
                    "0" => Action::Fit,
                    _ if modifiers.control || modifiers.alt => return,
                    "delete" | "backspace" => Action::Delete,
                    "left" => Action::Nudge(Pt::from_xy(-step, 0.), event.is_held),
                    "right" => Action::Nudge(Pt::from_xy(step, 0.), event.is_held),
                    "up" => Action::Nudge(Pt::from_xy(0., -step), event.is_held),
                    "down" => Action::Nudge(Pt::from_xy(0., step), event.is_held),
                    _ if event.is_held => return,
                    "tab" => {
                        let Some(next) = ToolStyle::current(editor).and_then(|style| style.step(modifiers.shift))
                        else {
                            return;
                        };
                        Action::Variant(next)
                    }
                    _ => {
                        if let Some(tool) = Tool::for_key(key) {
                            Action::Choose(tool)
                        } else if let Some(color) = color_for_key(key) {
                            Action::Color(color)
                        } else {
                            return;
                        }
                    }
                };
                self.action(action, w, cx);
            }
        }
    }

    pub(super) fn palette(&self, w: &Window, cx: &App) -> Palette {
        display_palette(self.model.read(cx).palette(), w.viewport_size().width.into())
    }

    fn area(&self, w: &Window, cx: &App) -> Canvas {
        canvas(window_size(w), self.palette(w, cx).text_size())
    }

    pub(super) fn action(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let area = self.area(w, cx);
        let styling = matches!(action, Action::Color(_) | Action::Size(_) | Action::Variant(_));
        if self.busy
            || (self.sheet.is_some()
                && !(styling
                    && matches!(
                        self.sheet,
                        Some(Sheet::Edit {
                            menu: EditMenu::Style,
                            ..
                        })
                    )))
            || (!styling && !self.finish_text(w, cx))
        {
            return;
        }
        let Screen::Edit(editor) = &mut self.screen else { return };
        if editor.dragging()
            || editor
                .label
                .as_ref()
                .is_some_and(|label| label.input.field.read(cx).is_composing())
        {
            return;
        }
        self.error = None;
        let unchanged_ink = matches!(action, Action::Color(color)
            if editor.selected_ink_layer().is_none() || color == editor.current_color());
        match action {
            Action::Export(output) => {
                let document = editor.document.clone();
                self.publish(document, output, w, cx);
                return;
            }
            Action::Choose(Tool::Redact) if editor.tool == Tool::Redact && editor.redaction == Redaction::Mosaic => {
                editor.choose(Tool::Redact);
                editor.redaction = Redaction::Blur;
            }
            Action::Choose(tool) => editor.choose(tool),
            Action::Variant(style) => style.apply(editor),
            Action::InsertBand => {
                editor.choose(Tool::Cut);
                editor.insert = true;
            }
            Action::Undo => editor.history(false),
            Action::Redo => editor.history(true),
            Action::Color(color) => {
                editor.color(color);
                if editor.label.is_none() {
                    self.model.update(cx, |m, _| m.screenshots.ink = Some(color));
                }
            }
            Action::Size(up) => {
                if let Some(width) = step_size(editor, up) {
                    self.model.update(cx, |m, _| m.screenshots.width = Some(width));
                }
            }
            Action::WheelSize(up) => {
                editor.change_size(up, Some(cx.background_executor().now()));
                if editor.selected.is_none() {
                    self.model.update(cx, |m, _| m.screenshots.width = Some(editor.width));
                }
            }
            Action::Nudge(delta, held) => editor.nudge(area, delta, held),
            Action::Duplicate => editor.duplicate(),
            Action::Delete => editor.delete(),
            Action::Zoom(scale) => editor.zoom_centered(area, scale),
            Action::Fit => editor.fit(),
        }
        if self.sheet.is_none()
            && let Some(label) = &editor.label
        {
            w.focus(&label.input.field.focus_handle(cx), cx);
        }
        if matches!(
            action,
            Action::Zoom(_) | Action::Fit | Action::Choose(_) | Action::InsertBand
        ) || unchanged_ink
            || (editor.selected.is_none() && (styling || matches!(action, Action::WheelSize(_) | Action::Nudge(..))))
        {
            cx.notify();
        } else {
            self.redraw(w, cx);
        }
    }

    fn begin_text(&mut self, at: Pt, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &mut self.screen else { return };
        let palette = display_palette(self.model.read(cx).palette(), w.viewport_size().width.into());
        editor.begin_text(at, index, |text| {
            let input = cx.new(|cx| {
                let mut input = TextInput::new("Type a label…", 512, cx)
                    .with_aria_label("Screenshot label")
                    .with_submit_cancel_keys(false);
                input.set_palette(palette.ui);
                input.set_text(text, cx);
                input.begin_writing(cx);
                input
            });
            w.prevent_default();
            w.focus(&input.focus_handle(cx), cx);
            LabelInput {
                _changes: cx.observe(&input, |_, _, cx| cx.notify()),
                field: input,
            }
        });
        cx.notify();
    }

    pub(super) fn cancel_text(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if let Screen::Edit(editor) = &mut self.screen
            && editor.label.take().is_some()
        {
            editor.choose(Tool::Select);
            w.focus(&self.focus, cx);
            self.error = None;
            cx.notify();
        }
    }

    pub(super) fn finish_text(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Screen::Edit(editor) = &mut self.screen else {
            return true;
        };
        let Some(label) = &editor.label else { return true };
        let input = label.input.field.read(cx);
        if input.is_composing() {
            return false;
        }
        let field = label.input.field.clone();
        if let Err(message) = editor.finish_text(input.text()) {
            self.error = Some(message);
            w.focus(&field.focus_handle(cx), cx);
            cx.notify();
            return false;
        }
        self.error = None;
        w.focus(&self.focus, cx);
        self.redraw(w, cx);
        true
    }

    pub(super) fn down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.sheet.is_some() {
            return;
        }
        let area = self.area(w, cx);
        self.error = None;
        if let Screen::Edit(editor) = &mut self.screen
            && editor.label.is_some()
        {
            w.prevent_default();
            match e.button {
                MouseButton::Left => {
                    self.finish_text(w, cx);
                }
                MouseButton::Right => self.cancel_text(w, cx),
                _ => {}
            }
            return;
        }
        match &mut self.screen {
            Screen::Pick(_) => cx.notify(),
            Screen::Edit(editor) => {
                let pos = position(e.position);
                let viewport = editor.viewport(area);
                let at = viewport.image(pos);
                let tolerance = 6. / viewport.scale;
                if e.button == MouseButton::Right {
                    editor.cancel();
                    self.redraw(w, cx);
                    return;
                }
                if editor.dragging() {
                    return;
                }
                if e.button == MouseButton::Middle {
                    editor.pan_from(pos);
                } else if e.button == MouseButton::Left && editor.begin_recrop(viewport, pos) {
                    cx.notify();
                    return;
                } else if e.button == MouseButton::Left && (editor.tool == Tool::Select || viewport.contains(pos)) {
                    if editor.tool == Tool::Sample {
                        if self.rendering {
                            self.error = Some("Image updating. Try sampling again.");
                        } else if let Some(color) = sample(&self.preview, viewport.crop, at) {
                            editor.sample(color);
                            self.model.update(cx, |m, _| m.screenshots.ink = Some(color));
                            if editor.selected_ink_layer().is_some() {
                                self.redraw(w, cx);
                                return;
                            }
                        } else {
                            self.error = Some("Pick a visible pixel.");
                        }
                        cx.notify();
                        return;
                    }
                    if editor.tool == Tool::Text {
                        self.begin_text(at, None, w, cx);
                        return;
                    }
                    if editor.tool == Tool::Select
                        && e.click_count == 2
                        && let Some(index) = editor.picture().hit(at, tolerance)
                        && let Shape::Text { .. } = editor.picture().layers[index].shape
                    {
                        let start = editor.picture().layers[index].start;
                        self.begin_text(start, Some(index), w, cx);
                        return;
                    }
                    if editor.tool == Tool::Cut && e.modifiers.control {
                        editor.insert = true;
                    }
                    editor.begin(at, tolerance);
                }
                cx.notify();
            }
        }
    }

    pub(super) fn release(&mut self, e: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        self.motion(e.position, e.modifiers, Some(e.button), w, cx);
    }

    pub(super) fn motion(
        &mut self,
        pos: Point<Pixels>,
        modifiers: Modifiers,
        release: Option<MouseButton>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.busy || self.sheet.is_some() {
            return;
        }
        let area = self.area(w, cx);
        let Screen::Edit(editor) = &mut self.screen else { return };
        if !editor.dragging() {
            return;
        }
        if release.is_some_and(|button| {
            button
                != if editor.panning() {
                    MouseButton::Middle
                } else {
                    MouseButton::Left
                }
        }) {
            return;
        }
        let pan = editor.panning();
        let at = if pan {
            position(pos)
        } else {
            editor.viewport(area).image(position(pos))
        };
        let redraw = editor.motion(at, modifiers.shift, modifiers.alt);
        if pan {
            editor.clamp_pan(area);
        }
        if release.is_some() {
            editor.finish();
        }
        if redraw || (release.is_some() && !pan) {
            self.redraw(w, cx);
        } else {
            cx.notify();
        }
    }

    pub(super) fn wheel(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.sheet.is_some() {
            return;
        }
        let area = self.area(w, cx);
        let delta = position(event.delta.pixel_delta(px(24.)));
        let editor = match &mut self.screen {
            Screen::Edit(editor) if !editor.dragging() && editor.label.is_none() => editor,
            _ => return,
        };
        if event.modifiers.control {
            if delta.y == 0. {
                return;
            }
            editor.zoom_at(
                area,
                position(event.position),
                if delta.y > 0. { 1.12 } else { 1. / 1.12 },
            );
        } else if editor.tool == Tool::Select && editor.selected.is_none() {
            let delta = if event.modifiers.shift {
                Pt::from_xy(delta.y, delta.x)
            } else {
                delta
            };
            editor.pan_by(area, delta);
        } else if delta.y != 0. {
            self.action(Action::WheelSize(delta.y > 0.), w, cx);
        }
        cx.notify();
    }
}
