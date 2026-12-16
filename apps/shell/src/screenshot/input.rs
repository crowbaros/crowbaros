// SPDX-License-Identifier: MIT
use crowbar_ui::TextInput;
use gpui::{prelude::*, *};
use tiny_skia::Point as Pt;

use super::{
    Output, Overlay, SHORTCUT_HEIGHT, Screen, Sheet, coords,
    document::{Mark, Shape},
    editor::{Label, Tool, color_for_key},
    lettering,
    menu::{Choice, EditMenu, navigate},
    picker::Mode,
};
use crate::{
    capture::{PixelRect, Selection},
    model::Popover,
};

pub(super) fn window_size(w: &Window) -> Pt {
    let size = w.viewport_size();
    Pt::from_xy(size.width.into(), size.height.into())
}

fn position(p: Point<Pixels>) -> Pt {
    Pt::from_xy(p.x.into(), p.y.into())
}

pub(super) fn sample(preview: &RenderImage, crop: PixelRect, at: Pt) -> Option<u32> {
    if preview.size(0) != size(crop.width.into(), crop.height.into()) {
        return None;
    }
    let x = (at.x as u32).saturating_sub(crop.x).min(crop.width - 1);
    let y = (at.y as u32).saturating_sub(crop.y).min(crop.height - 1);
    let offset = (y as usize * crop.width as usize + x as usize) * 4;
    let bgra = preview.as_bytes(0)?.get(offset..offset + 4)?;
    (bgra[3] != 0).then(|| u32::from_be_bytes([0, bgra[2], bgra[1], bgra[0]]))
}

#[derive(Clone, Copy)]
pub(super) enum Action {
    Choose(Tool),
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

impl Overlay {
    pub(super) fn discard(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.busy && self.sheet.is_none() && self.active(w, cx) {
            self.close(w, cx);
            if let Some(previous) = self.previous.take() {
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
            Screen::Pick(picker, _) => {
                if picker.cancel_drag() {
                    cx.notify();
                    return;
                }
            }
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
        if self.busy || self.sheet.is_some() {
            return;
        }
        match &self.screen {
            Screen::Pick(picker, _) => {
                if !picker.dragging()
                    && let Some(selection) = picker.selection()
                {
                    self.capture(selection, w, cx);
                }
            }
            Screen::Edit(editor) => {
                if editor.dragging() {
                    return;
                }
                if editor.label.is_some() {
                    self.finish_text(w, cx);
                } else if let Some(index) = editor.selected
                    && let Shape::Text { .. } = editor.picture().layers[index].shape
                {
                    self.begin_text(editor.picture().layers[index].start, Some(index), w, cx);
                } else {
                    self.action(Action::Export(Output::Both), w, cx);
                }
            }
        }
    }

    pub(super) fn set_sheet(&mut self, sheet: Option<Sheet>) {
        self.repeat_key = None;
        self.sheet = sheet;
    }

    pub(super) fn shortcuts(&mut self, cx: &mut Context<Self>) {
        let available = match &self.screen {
            Screen::Pick(picker, _) => !picker.dragging(),
            Screen::Edit(editor) => editor.label.is_none() && !editor.dragging(),
        };
        if !self.busy && available {
            self.set_sheet(if matches!(self.sheet, Some(Sheet::Shortcuts(_))) {
                None
            } else {
                Some(Sheet::Shortcuts(ScrollHandle::new()))
            });
            cx.notify();
        }
    }

    pub(super) fn choose_mode(&mut self, mode: Mode, cx: &mut Context<Self>) {
        if matches!(self.sheet, Some(Sheet::Modes(_)))
            && let Screen::Pick(picker, _) = &mut self.screen
        {
            picker.set_mode(mode);
            self.set_sheet(None);
            cx.notify();
        }
    }

    pub(super) fn close_sheet(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        self.set_sheet(None);
        if let Screen::Edit(editor) = &self.screen
            && let Some(label) = &editor.label
        {
            w.focus(&label.input.focus_handle(cx), cx);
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
                .is_some_and(|label| menu != EditMenu::Style || label.input.read(cx).is_composing())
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
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if mods.control || mods.alt || mods.function || mods.platform {
            return;
        }
        match &mut self.sheet {
            Some(Sheet::Edit { .. }) => return self.edit_menu_key(event, w, cx),
            Some(Sheet::Shortcuts(scroll)) => {
                let max = scroll.max_offset().y;
                let step = px(SHORTCUT_HEIGHT);
                let page = (scroll.bounds().size.height - step).max(step);
                let offset = scroll.offset().y;
                let next = match key {
                    "home" => px(0.),
                    "end" => -max,
                    "up" => offset + step,
                    "down" => offset - step,
                    "pageup" => offset + page,
                    "pagedown" => offset - page,
                    _ => return,
                };
                scroll.set_offset(point(px(0.), next.clamp(-max, px(0.))));
            }
            Some(Sheet::Modes(mode)) => {
                if crowbar_ui::is_activate_key(event) {
                    let choice = *mode;
                    self.choose_mode(choice, cx);
                    return;
                }
                *mode = match key {
                    "home" => Mode::Smart,
                    "end" => Mode::Display,
                    "tab" if mods.shift => mode.step(3),
                    "left" => mode.step(3),
                    "right" | "tab" => mode.step(1),
                    "up" | "down" => mode.step(2),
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
        if event.is_held {
            if self.repeat_key.as_ref() != Some(&event.keystroke) {
                return;
            }
        } else {
            self.repeat_key = Some(event.keystroke.clone());
        }
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if key == "escape" && !modifiers.modified() && !event.is_held {
            self.escape(w, cx);
            cx.stop_propagation();
            return;
        }
        if !event.is_held
            && !matches!(&self.screen, Screen::Edit(e) if e.label.is_some())
            && (key == "?" || (key == "/" && modifiers.shift) || event.keystroke.key_char.as_deref() == Some("?"))
        {
            self.shortcuts(cx);
            return;
        }
        if self.sheet.is_some() {
            self.sheet_key(event, w, cx);
            cx.stop_propagation();
            return;
        }
        if key == "enter" && !modifiers.modified() && !event.is_held {
            self.enter(w, cx);
            return;
        }
        match &mut self.screen {
            Screen::Pick(picker, _) => {
                if modifiers.control && key == "a" && !event.is_held {
                    self.capture(Selection::Display, w, cx);
                    return;
                }
                if modifiers.alt || modifiers.control || event.is_held {
                    return;
                }
                match key {
                    "m" if !picker.dragging() => {
                        let mode = picker.mode;
                        self.set_sheet(Some(Sheet::Modes(mode)));
                    }
                    "space" if !picker.dragging() => picker.tools_at_top = !picker.tools_at_top,
                    "tab" => picker.aspect.cycle(modifiers.shift),
                    "e" | "a" => picker.annotate = !picker.annotate,
                    "r" => picker.restore(self.model.read(cx).last_region.as_ref()),
                    "d" => picker.set_mode(Mode::Display),
                    "w" => picker.set_mode(Mode::Window),
                    "left" | "up" => picker.step_window(true),
                    "right" | "down" => picker.step_window(false),
                    _ => return,
                }
                cx.notify();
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

    pub(super) fn action(&mut self, action: Action, w: &mut Window, cx: &mut Context<Self>) {
        let styling = matches!(action, Action::Color(_) | Action::Size(_));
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
        if editor.dragging() {
            return;
        }
        self.error = None;
        match action {
            Action::Export(output) => {
                let document = editor.document.clone();
                self.publish(document, output, w, cx);
                return;
            }
            Action::Choose(tool) => editor.choose(tool),
            Action::InsertBand => {
                editor.choose(Tool::Cut);
                editor.insert = true;
            }
            Action::Undo => editor.history(false),
            Action::Redo => editor.history(true),
            Action::Color(color) => editor.color(color),
            Action::Size(up) => editor.change_size(up, None),
            Action::WheelSize(up) => editor.change_size(up, Some(cx.background_executor().now())),
            Action::Nudge(delta, held) => editor.nudge(window_size(w), delta, held),
            Action::Duplicate => editor.duplicate(),
            Action::Delete => editor.delete(),
            Action::Zoom(scale) => editor.zoom_centered(window_size(w), scale),
            Action::Fit => editor.fit(),
        }
        if self.sheet.is_none()
            && let Some(label) = &editor.label
        {
            w.focus(&label.input.focus_handle(cx), cx);
        }
        if matches!(
            action,
            Action::Zoom(_) | Action::Fit | Action::Choose(_) | Action::InsertBand
        ) || (editor.selected.is_none()
            && matches!(
                action,
                Action::Color(_) | Action::Size(_) | Action::WheelSize(_) | Action::Nudge(..)
            ))
        {
            cx.notify();
        } else {
            self.redraw(w, cx);
        }
    }

    fn begin_text(&mut self, at: Pt, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &mut self.screen else { return };
        let palette = self.model.read(cx).palette();
        let (text, color, width, pill, wrap) = if let Some(index) = index {
            let mark = &editor.document.picture.layers[index];
            let Shape::Text { text, pill, wrap } = &mark.shape else {
                return;
            };
            (text.as_ref(), mark.color, mark.width, *pill, *wrap)
        } else {
            (
                "",
                editor.color,
                editor.width,
                editor.pill,
                editor.picture().crop.width as f32,
            )
        };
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
        editor.selected = None;
        editor.label = Some(Label {
            _changes: cx.observe(&input, |_, _, cx| cx.notify()),
            input,
            point: at,
            index,
            color,
            width,
            pill,
            wrap,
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
        let input = label.input.read(cx);
        if input.is_composing() {
            return false;
        }
        let text = input.text().trim();
        let mut picture = editor.document.picture.clone();
        if text.is_empty() {
            if let Some(index) = label.index {
                picture.layers.remove(index);
            }
        } else {
            let crop = picture.crop;
            let wrap = label.wrap;
            let size = match lettering::text_extent(text, label.width, wrap) {
                Ok(size) => size,
                Err(message) => {
                    self.error = Some(message);
                    w.focus(&label.input.focus_handle(cx), cx);
                    cx.notify();
                    return false;
                }
            };
            let start = if label.index.is_some() {
                label.point
            } else {
                Pt::from_xy(
                    label
                        .point
                        .x
                        .min((crop.x + crop.width) as f32 - size.x)
                        .max(crop.x as f32),
                    label
                        .point
                        .y
                        .min((crop.y + crop.height) as f32 - size.y)
                        .max(crop.y as f32),
                )
            };
            let mark = Mark {
                shape: Shape::Text {
                    text: text.into(),
                    pill: label.pill,
                    wrap,
                },
                start,
                end: start + size,
                width: label.width,
                color: label.color,
            };
            if let Some(index) = label.index {
                picture.layers[index] = mark;
            } else {
                picture.layers.push(mark);
            }
        }
        if picture.layers != editor.document.picture.layers {
            editor.document.commit(picture);
        }
        self.error = None;
        editor.label = None;
        editor.choose(Tool::Select);
        w.focus(&self.focus, cx);
        self.redraw(w, cx);
        true
    }

    pub(super) fn down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || self.sheet.is_some() {
            return;
        }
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
            Screen::Pick(picker, _) => {
                if e.button == MouseButton::Left && e.click_count == 1 {
                    picker.press(coords(&picker.target, e.position, w));
                }
                cx.notify();
            }
            Screen::Edit(editor) => {
                let pos = position(e.position);
                let viewport = editor.viewport(window_size(w));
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
                            if editor.selected.is_some() {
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
        match &mut self.screen {
            Screen::Pick(picker, _) => {
                if let Some(button) = release {
                    if button == MouseButton::Left
                        && let Some(selection) = picker.release(coords(&picker.target, pos, w))
                    {
                        self.capture(selection, w, cx);
                    }
                } else {
                    picker.move_to(coords(&picker.target, pos, w));
                }
                cx.notify();
            }
            Screen::Edit(editor) => {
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
                    editor.viewport(window_size(w)).image(position(pos))
                };
                let redraw = editor.motion(at, modifiers.shift, modifiers.alt);
                if pan {
                    editor.clamp_pan(window_size(w));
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
        }
    }

    pub(super) fn wheel(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &mut self.screen else { return };
        if self.busy || self.sheet.is_some() || editor.label.is_some() || editor.dragging() {
            return;
        }
        let delta = position(event.delta.pixel_delta(px(24.)));
        if event.modifiers.control {
            if delta.y == 0. {
                return;
            }
            editor.zoom_at(
                window_size(w),
                position(event.position),
                if delta.y > 0. { 1.12 } else { 1. / 1.12 },
            );
        } else if editor.tool == Tool::Select && editor.selected.is_none() {
            let delta = if event.modifiers.shift {
                Pt::from_xy(delta.y, delta.x)
            } else {
                delta
            };
            editor.pan_by(window_size(w), delta);
        } else if delta.y != 0. {
            self.action(Action::WheelSize(delta.y > 0.), w, cx);
        }
        cx.notify();
    }
}
