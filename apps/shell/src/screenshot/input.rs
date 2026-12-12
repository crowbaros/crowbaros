// SPDX-License-Identifier: MIT
use crowbar_ui::TextInput;
use gpui::{prelude::*, *};
use tiny_skia::Point as Pt;

use super::{
    Output, Overlay, Screen, coords,
    document::{Mark, Shape},
    editor::{COLORS, Label, TOOLS, Tool, times},
    picker::Mode,
    raster,
};
use crate::{capture::Selection, model::Popover};

pub(super) fn window_size(w: &Window) -> Pt {
    let size = w.viewport_size();
    Pt::from_xy(size.width.into(), size.height.into())
}

fn position(p: Point<Pixels>) -> Pt {
    Pt::from_xy(p.x.into(), p.y.into())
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
    Nudge(Pt),
    Zoom(f32),
    Fit,
    Export(Output),
}

impl Overlay {
    pub(super) fn escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        if self.help {
            self.help = false;
            cx.notify();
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
                if editor.label.take().is_some() {
                    w.focus(&self.focus, cx);
                    cx.notify();
                    return;
                }
                if editor.dragging() {
                    editor.cancel();
                    self.redraw(w, cx);
                    return;
                }
            }
        }
        self.close(w, cx);
    }

    pub(super) fn enter(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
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

    pub(super) fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let modifiers = event.keystroke.modifiers;
        let key = event.keystroke.key.as_str();
        if !event.is_held
            && !matches!(&self.screen, Screen::Edit(e) if e.label.is_some())
            && (key == "?" || (key == "/" && modifiers.shift) || event.keystroke.key_char.as_deref() == Some("?"))
        {
            self.help = !self.help;
            cx.notify();
            return;
        }
        match &mut self.screen {
            Screen::Pick(picker, _) => {
                if modifiers.control && key == "a" {
                    self.capture(Selection::Display, w, cx);
                    return;
                }
                if modifiers.alt || modifiers.control || event.is_held {
                    return;
                }
                match key {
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
                let step = if modifiers.shift { 10. } else { 1. };
                let action = match key {
                    "z" if modifiers.control && !modifiers.shift => Action::Undo,
                    "y" | "z" if modifiers.control => Action::Redo,
                    "d" if modifiers.alt => Action::Duplicate,
                    "x" if modifiers.control => Action::InsertBand,
                    "c" if modifiers.control => Action::Export(Output::Copy),
                    "s" if modifiers.control && !modifiers.shift => Action::Export(Output::Save),
                    "+" | "=" => Action::Zoom(1.25),
                    "-" => Action::Zoom(0.8),
                    "0" => Action::Fit,
                    _ if modifiers.control || modifiers.alt => return,
                    "delete" | "backspace" => Action::Delete,
                    "left" => Action::Nudge(Pt::from_xy(-step, 0.)),
                    "right" => Action::Nudge(Pt::from_xy(step, 0.)),
                    "up" => Action::Nudge(Pt::from_xy(0., -step)),
                    "down" => Action::Nudge(Pt::from_xy(0., step)),
                    _ if event.is_held => return,
                    _ => {
                        if let Some((tool, _, _)) = TOOLS.iter().find(|(_, _, shortcut)| key == *shortcut) {
                            Action::Choose(*tool)
                        } else if let Ok(n @ 1..=8) = key.parse::<usize>() {
                            Action::Color(COLORS[n - 1])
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
        if self.busy || !self.finish_text(w, cx) {
            return;
        }
        let Screen::Edit(editor) = &mut self.screen else { return };
        if editor.dragging() {
            return;
        }
        self.error = None;
        self.help = false;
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
            Action::Size(up) => editor.change_size(up),
            Action::Nudge(delta) => editor.nudge(delta, false),
            Action::Duplicate => editor.nudge(Pt::from_xy(12., 12.), true),
            Action::Delete => editor.delete(),
            Action::Zoom(scale) => editor.zoom_at(window_size(w), times(window_size(w), 0.5), scale),
            Action::Fit => editor.fit(),
        }
        if matches!(
            action,
            Action::Zoom(_) | Action::Fit | Action::Choose(_) | Action::InsertBand
        ) || (editor.selected.is_none() && matches!(action, Action::Color(_) | Action::Size(_) | Action::Nudge(_)))
        {
            cx.notify();
        } else {
            self.redraw(w, cx);
        }
    }

    fn begin_text(&mut self, at: Pt, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &mut self.screen else { return };
        let palette = self.model.read(cx).palette();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Type a label…", 512, cx)
                .with_aria_label("Screenshot label")
                .with_submit_cancel_keys(false);
            input.set_palette(palette.ui);
            if let Some(index) = index {
                let mark = &editor.document.picture.layers[index];
                if let Shape::Text { text, pill } = &mark.shape {
                    input.set_text(text.as_ref(), cx);
                    editor.color = mark.color;
                    editor.width = mark.width;
                    editor.pill = *pill;
                }
            }
            input
        });
        w.prevent_default();
        w.focus(&input.focus_handle(cx), cx);
        editor.label = Some(Label {
            input,
            point: at,
            index,
        });
        cx.notify();
    }

    fn finish_text(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        let Screen::Edit(editor) = &mut self.screen else {
            return true;
        };
        let Some(label) = &editor.label else { return true };
        let input = label.input.read(cx);
        if input.is_composing() {
            return false;
        }
        let text = input.text().trim();
        if !text.is_empty() {
            let mut picture = editor.document.picture.clone();
            let crop = picture.crop;
            let Ok(size) = raster::text_extent(text, editor.width, crop.width as f32) else {
                self.error = Some("Label too large. Shorten it and try again.");
                cx.notify();
                return false;
            };
            let start = Pt::from_xy(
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
            );
            let mark = Mark {
                shape: Shape::Text {
                    text: text.into(),
                    pill: editor.pill,
                },
                start,
                end: start + size,
                width: editor.width,
                color: editor.color,
            };
            if let Some(index) = label.index {
                picture.layers[index] = mark;
            } else {
                picture.layers.push(mark);
            }
            editor.document.commit(picture);
        }
        editor.label = None;
        editor.choose(Tool::Select);
        w.focus(&self.focus, cx);
        self.redraw(w, cx);
        true
    }

    pub(super) fn down(&mut self, e: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.busy || !self.finish_text(w, cx) {
            return;
        }
        self.error = None;
        self.help = false;
        match &mut self.screen {
            Screen::Pick(picker, _) => {
                if e.button == MouseButton::Left {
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
                } else if e.button == MouseButton::Left && viewport.contains(pos) {
                    if editor.tool == Tool::Sample {
                        let crop = viewport.crop;
                        let x = at.x as usize - crop.x as usize;
                        let y = at.y as usize - crop.y as usize;
                        let offset = (y * crop.width as usize + x) * 4;
                        if !self.rendering
                            && let Some(bgra) = self.preview.as_bytes(0).and_then(|bytes| bytes.get(offset..offset + 4))
                        {
                            editor.color = u32::from_be_bytes([0, bgra[2], bgra[1], bgra[0]]);
                            editor.choose(Tool::Select);
                            cx.notify();
                        }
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
        if self.busy {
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
                let at = if editor.panning() {
                    position(pos)
                } else {
                    editor.viewport(window_size(w)).image(position(pos))
                };
                let redraw = editor.motion(at, modifiers.shift, modifiers.alt);
                if release.is_some() {
                    editor.finish();
                }
                if redraw || release.is_some() {
                    self.redraw(w, cx);
                } else {
                    cx.notify();
                }
            }
        }
    }

    pub(super) fn wheel(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Screen::Edit(editor) = &mut self.screen else { return };
        if self.busy || editor.label.is_some() || editor.dragging() {
            return;
        }
        let delta = position(event.delta.pixel_delta(px(24.)));
        if event.modifiers.control {
            editor.zoom_at(
                window_size(w),
                position(event.position),
                if delta.y > 0. { 1.12 } else { 1. / 1.12 },
            );
        } else if editor.tool == Tool::Select && editor.selected.is_none() {
            editor.pan += if event.modifiers.shift {
                Pt::from_xy(delta.y, delta.x)
            } else {
                delta
            };
        } else {
            self.action(Action::Size(delta.y > 0.), w, cx);
        }
        cx.notify();
    }
}
