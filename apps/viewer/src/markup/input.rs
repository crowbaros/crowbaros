// SPDX-License-Identifier: MIT
use super::*;
use crowbar_markup::{Shape, color_for_key};
use gpui::{Focusable, KeyDownEvent, MouseUpEvent};

fn point_at(at: Point<Pixels>) -> Pt {
    Pt::from_xy(at.x.into(), at.y.into())
}

fn local(view: Viewport, at: Pt) -> (f64, f64) {
    let p = view.image(at);
    (
        f64::from(p.x) - f64::from(view.crop.x),
        f64::from(p.y) - f64::from(view.crop.y),
    )
}

impl Markup {
    fn move_region(&mut self, key: &str, resize: bool) {
        let crop = self.editor.picture().crop;
        let (w, h) = (f64::from(crop.width), f64::from(crop.height));
        let r = self.region.get_or_insert(Region {
            start: ((w * 0.25).floor(), (h * 0.25).floor()),
            end: ((w * 0.75).ceil(), (h * 0.75).ceil()),
        });
        let (mut x, mut y) = (
            r.start.0.min(r.end.0).clamp(0., w - 1.),
            r.start.1.min(r.end.1).clamp(0., h - 1.),
        );
        let mut right = r.start.0.max(r.end.0).clamp(x + 1., w);
        let mut bottom = r.start.1.max(r.end.1).clamp(y + 1., h);
        let (dx, dy): (f64, f64) = match key {
            "left" => (-1., 0.),
            "right" => (1., 0.),
            "up" => (0., -1.),
            _ => (0., 1.),
        };
        if resize {
            right = (right + dx).clamp(x + 1., w);
            bottom = (bottom + dy).clamp(y + 1., h);
        } else {
            let (dx, dy) = (dx.clamp(-x, (w - right).max(0.)), dy.clamp(-y, (h - bottom).max(0.)));
            x += dx;
            y += dy;
            right += dx;
            bottom += dy;
        }
        *r = Region {
            start: (x, y),
            end: (right, bottom),
        };
    }
}

impl Viewer {
    pub(super) fn pick_tool(&mut self, tool: Option<Tool>, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        if self.busy || m.editor.label.is_some() || m.editor.dragging() || m.discard.is_some() {
            return;
        }
        m.lasso = tool.is_none();
        m.selecting = false;
        m.region = None;
        m.editor.choose(tool.unwrap_or(Tool::Select));
        self.status.clear();
        cx.notify();
    }

    pub(super) fn markup_down(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        if self.busy || m.discard.is_some() || m.editor.label.is_some() {
            return;
        }
        self.focus.focus(w, cx);
        let at = point_at(event.position);
        let editor = &mut m.editor;
        let view = editor.viewport(canvas(w, self.palette));
        if !m.lasso && editor.begin_recrop(view, at) {
            cx.notify();
            return;
        }
        if !view.contains(at) {
            return;
        }
        let p = view.image(at);
        let tolerance = 6. / view.scale;
        if m.lasso {
            m.selecting = true;
            let start = local(view, at);
            m.region = Some(Region { start, end: start });
        } else if editor.tool == Tool::Sample {
            if !m.rendering
                && m.preview.size(0) == size(view.crop.width.into(), view.crop.height.into())
                && let Some(bytes) = m.preview.as_bytes(0)
                && let Some(color) = view.crop.sample_bgra(bytes, p)
            {
                editor.sample(color);
                self.redraw_markup(cx);
            }
            return;
        } else if editor.tool == Tool::Text || (editor.tool == Tool::Select && event.click_count == 2) {
            let label = editor
                .picture()
                .hit(p, tolerance)
                .filter(|i| matches!(editor.picture().layers[*i].shape, Shape::Text { .. }));
            if editor.tool == Tool::Text || label.is_some() {
                self.start_label(p, label, w, cx);
            }
            return;
        } else {
            editor.begin(p, tolerance);
            if editor.tool == Tool::Select && !editor.dragging() {
                editor.pan_from(at);
            }
        }
        cx.notify();
    }

    pub(super) fn markup_motion(&mut self, event: &MouseMoveEvent, w: &mut Window, cx: &mut Context<Self>) {
        if event.pressed_button != Some(MouseButton::Left) || self.busy {
            return;
        }
        let Some(m) = &mut self.markup else { return };
        let at = point_at(event.position);
        let view = m.editor.viewport(canvas(w, self.palette));
        if m.selecting
            && let Some(region) = &mut m.region
        {
            region.end = local(view, at);
            cx.notify();
        } else if m.editor.dragging() {
            let p = if m.editor.panning() { at } else { view.image(at) };
            if m.editor.motion(p, event.modifiers.shift, event.modifiers.alt) {
                self.redraw_markup(cx);
            } else {
                cx.notify();
            }
        }
    }

    pub(super) fn markup_up(&mut self, event: &MouseUpEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        let view = m.editor.viewport(canvas(w, self.palette));
        let at = point_at(event.position);
        if m.selecting
            && let Some(region) = &mut m.region
        {
            region.end = local(view, at);
            m.selecting = false;
            let (width, height) = region.size();
            if width.min(height) * f64::from(view.scale) >= 3. && m.selection().is_some() {
                self.ask_markup(cx);
            } else {
                m.region = None;
                cx.notify();
            }
        } else if m.editor.dragging() {
            let panning = m.editor.panning();
            m.editor.motion(
                if panning { at } else { view.image(at) },
                event.modifiers.shift,
                event.modifiers.alt,
            );
            m.editor.finish();
            if panning {
                cx.notify();
            } else {
                self.redraw_markup(cx);
            }
        }
    }

    fn start_label(&mut self, point: Pt, index: Option<usize>, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        let at = index.map_or(point, |i| m.editor.picture().layers[i].start);
        m.editor.begin_text(at, index, |text| {
            let field = cx.new(|cx| {
                let mut input = TextInput::new("Type a label…", 512, cx)
                    .with_aria_label("Markup label")
                    .with_submit_cancel_keys(false);
                input.set_palette(self.palette);
                input.set_text(text, cx);
                input.begin_writing(cx);
                input
            });
            w.prevent_default();
            w.focus(&field.focus_handle(cx), cx);
            field
        });
        cx.notify();
    }

    pub(super) fn finish_label(&mut self, commit: bool, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        let Some(label) = &m.editor.label else { return };
        if label.input.read(cx).is_composing() {
            return;
        }
        if !commit {
            m.editor.label = None;
            m.editor.choose(Tool::Select);
        } else if let Err(error) = m.editor.finish_text(label.input.read(cx).text()) {
            self.status = error.into();
            cx.notify();
            return;
        }
        self.focus.focus(w, cx);
        self.redraw_markup(cx);
    }

    pub(crate) fn may_close(&mut self, w: &mut Window, cx: &mut Context<Self>) -> bool {
        if self.trim.is_some() {
            return trim::may_leave(self, trim::Leave::Window, w, cx);
        }
        let Some(m) = &mut self.markup else {
            return self.may_leave_fill(false, w, cx);
        };
        if self.busy
            || m.editor.dragging()
            || m.selecting
            || m.editor
                .label
                .as_ref()
                .is_some_and(|label| label.input.read(cx).is_composing())
        {
            return false;
        }
        if !m.edited() && m.editor.label.is_none() {
            return self.may_leave_fill(false, w, cx);
        }
        m.discard = Some(Discard::CloseWindow);
        self.focus.focus(w, cx);
        cx.notify();
        false
    }

    pub(super) fn discard_edits(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        match self.markup.as_ref().and_then(|m| m.discard) {
            Some(Discard::CloseWindow) => {
                if self.may_leave_fill(false, w, cx) {
                    w.remove_window();
                }
            }
            Some(Discard::LeaveMarkup) => self.close_markup(w, cx),
            None => {}
        }
    }

    pub(super) fn dismiss_markup(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        if self.busy {
            return;
        }
        if m.discard.take().is_some() {
            if let Some(label) = &m.editor.label {
                w.focus(&label.input.focus_handle(cx), cx);
            }
        } else if m.editor.label.is_some() {
            return self.finish_label(false, w, cx);
        } else if m.editor.dragging() {
            m.editor.cancel();
            return self.redraw_markup(cx);
        } else if m.region.take().is_some() || m.editor.selected.take().is_some() {
            m.selecting = false;
            self.status.clear();
        } else if m.edited() {
            m.discard = Some(Discard::LeaveMarkup);
        } else {
            return self.close_markup(w, cx);
        }
        cx.notify();
    }

    pub(super) fn markup_key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(m) = &mut self.markup else { return };
        if self.busy {
            return;
        }
        let key = event.keystroke.key.as_str();
        let mods = event.keystroke.modifiers;
        if key == "escape" && !event.is_held {
            self.dismiss_markup(w, cx);
        } else if m.discard.is_some() {
            if key == "enter" && !event.is_held {
                self.discard_edits(w, cx);
            }
        } else if mods.control && key == "q" && !event.is_held {
            if self.may_close(w, cx) {
                w.remove_window();
            }
        } else if m.editor.label.is_some() {
            if key == "enter" && !event.is_held {
                self.finish_label(true, w, cx);
            } else {
                return;
            }
        } else if m.editor.dragging() || m.selecting || mods.platform || mods.function {
            return;
        } else if mods.control && !event.is_held {
            match key {
                "a" if mods.shift => self.ask_markup(cx),
                "l" if mods.shift => self.pick_tool(None, cx),
                "p" if mods.shift => self.save_picture(true, w, cx),
                "s" => self.save_copy(w, cx),
                "z" | "y" => {
                    m.editor.history(key == "y" || mods.shift);
                    m.region = None;
                    self.redraw_markup(cx);
                }
                "x" => {
                    m.lasso = false;
                    m.region = None;
                    m.editor.choose(Tool::Cut);
                    m.editor.insert = true;
                    cx.notify();
                }
                _ => return,
            }
        } else if m.lasso && !mods.control && matches!(key, "left" | "right" | "up" | "down") {
            m.move_region(key, mods.shift);
            cx.notify();
        } else if m.lasso && key == "enter" && !event.is_held {
            self.ask_markup(cx);
        } else if !mods.control {
            let editor = &mut m.editor;
            match key {
                "d" if mods.alt && !event.is_held => editor.duplicate(),
                _ if mods.alt => return,
                "delete" | "backspace" => editor.delete(),
                "+" | "=" | "-" => editor.zoom_centered(canvas(w, self.palette), if key == "-" { 0.8 } else { 1.25 }),
                "0" => editor.fit(),
                "[" | "]" => editor.change_size(key == "]", None),
                "left" | "right" | "up" | "down" => {
                    let step = if mods.shift { 10. } else { 1. };
                    let delta = match key {
                        "left" => Pt::from_xy(-step, 0.),
                        "right" => Pt::from_xy(step, 0.),
                        "up" => Pt::from_xy(0., -step),
                        _ => Pt::from_xy(0., step),
                    };
                    editor.nudge(canvas(w, self.palette), delta, event.is_held);
                }
                "enter" if !event.is_held && editor.selected.is_some() => {
                    let index = editor.selected;
                    return self.start_label(Pt::zero(), index, w, cx);
                }
                _ if !event.is_held && Tool::for_key(key).is_some() => return self.pick_tool(Tool::for_key(key), cx),
                _ if let Some(color) = color_for_key(key) => editor.color(color),
                _ => return,
            }
            self.redraw_markup(cx);
        }
        cx.stop_propagation();
    }
}
