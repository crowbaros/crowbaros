// SPDX-License-Identifier: MIT
mod controls;
mod edit;
mod menus;
mod precision;
mod recent;
mod sheets;

use crowbar_markup::{Point as Pt, Region, Shape};
use gpui::{prelude::*, *};
use std::sync::Arc;

use super::{
    Overlay, Screen, Sheet,
    editor::{Editor, Tool, Viewport, canvas},
    input::window_size,
    picker::{Mode, Picker},
};
use crate::{
    capture::{FrozenOutput, Selection},
    theme::Palette,
    ui::hint,
};

const READOUT_LINE: f32 = 19.;
const TOOL_ROW: f32 = 28.;
const NARROWEST: f32 = 213.;

fn cramped(size: Pt, p: Palette) -> bool {
    size.x < f32::from(p.grow(NARROWEST))
}

fn taller_tools(p: Palette) -> f32 {
    2. * (f32::from(p.grow(TOOL_ROW)) - TOOL_ROW)
}

fn rect(x: f32, y: f32, width: f32, height: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height))
}

fn picture_edge(at: Pt, size: Pt, ink: u32, paper: u32, dashed: bool) -> [Div; 2] {
    let edge = || rect(at.x, at.y, size.x, size.y);
    let line = if dashed {
        edge().border_2().border_dashed()
    } else {
        edge().border_1()
    };
    [edge().border_2().border_color(rgb(paper)), line.border_color(rgb(ink))]
}

fn strip(top: bool) -> Div {
    div()
        .absolute()
        .left_0()
        .w_full()
        .flex()
        .justify_center()
        .when(top, |s| s.top(px(16.)))
        .when(!top, |s| s.bottom(px(16.)))
}

fn card(p: Palette) -> Div {
    div()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(4.))
        .p(px(6.))
        .bg(rgb(p.canvas))
        .border_1()
        .border_color(rgb(p.line))
        .rounded(px(12.))
        .shadow_md()
}

fn panel(p: Palette) -> Div {
    card(p).on_any_mouse_down(|_, _, cx| cx.stop_propagation())
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, p: Palette, primary: bool) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .debug_selector(|| label.to_string())
        .role(Role::Button)
        .aria_label(label)
        .h(p.grow(32.))
        .px(px(9.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .font_weight(p.interface.emphasis())
        .cursor_pointer()
        .when(primary, |d| d.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
        .when(!primary, |d| d.hover(move |d| d.bg(rgb(p.surface_elevated))))
}

fn menu_item(item: Stateful<Div>, focus: Option<&FocusHandle>, filled: bool, p: Palette) -> Stateful<Div> {
    item.border_2()
        .border_color(transparent_black())
        .when_some(focus, |d, handle| {
            d.track_focus(handle)
                .border_dashed()
                .border_color(rgb(if filled { p.on_accent } else { p.focus }))
        })
}

impl Render for Overlay {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let size = window_size(w);
        let showing_sheet = self.sheet.is_some();
        let editing = match &self.screen {
            Screen::Edit(editor) if !showing_sheet && !self.busy => editor
                .label
                .as_ref()
                .and_then(|label| crowbar_ui::TextInput::editing_overlay(&label.input.field, w, cx)),
            _ => None,
        };
        let showing_popup = showing_sheet || editing.is_some();
        self.require_fresh_press |= showing_popup;
        let content = match &self.screen {
            Screen::Pick(picker, frozen) => self.picker(picker, frozen, p, size, cx),
            Screen::Edit(editor) => self.editor(editor, p, size, cx),
        };
        div()
            .id("screenshot")
            .size_full()
            .relative()
            .overflow_hidden()
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .text_color(rgb(p.text))
            .when(
                !matches!(
                    self.sheet,
                    Some(Sheet::Modes(_) | Sheet::Recents(_) | Sheet::Edit { cursor: Some(_), .. })
                ),
                |el| el.track_focus(&self.focus),
            )
            .key_context("Screenshot")
            .on_key_down(cx.listener(Self::key))
            .on_key_up(cx.listener(|s, event: &KeyUpEvent, _, _| {
                if event.keystroke.key == "space"
                    && let Screen::Pick(picker, frozen) = &mut s.screen
                {
                    picker.space(false, frozen);
                }
            }))
            .on_modifiers_changed(cx.listener(|s, event: &ModifiersChangedEvent, _, cx| {
                if let Screen::Pick(picker, _) = &mut s.screen {
                    picker.loupe.hold(event.modifiers.alt);
                    cx.notify();
                }
            }))
            .capture_any_mouse_down(cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                if s.sheet.is_some() != showing_sheet
                    || (!showing_popup && s.require_fresh_press && event.click_count > 1)
                {
                    cx.stop_propagation();
                } else if !showing_popup {
                    s.require_fresh_press = false;
                }
            }))
            .on_any_mouse_down(cx.listener(Self::down))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| s.motion(e.position, e.modifiers, None, w, cx)))
            .capture_any_mouse_up(cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::release))
            .on_scroll(cx.listener(Self::wheel))
            .child(content)
            .children(editing)
            .when_some(
                if self.busy {
                    Some("Preparing screenshot…")
                } else if self.empty_recall.is_some() {
                    Some(super::NO_RECENT)
                } else {
                    self.error
                },
                |d, message| {
                    d.child(
                        strip(true).top(px((size.y * 0.4).min(78.))).child(
                            card(p)
                                .id("screenshot-status")
                                .role(Role::Status)
                                .aria_label(message)
                                .max_w(px((size.x - 12.).max(1.)))
                                .px(px(10.))
                                .child(message),
                        ),
                    )
                },
            )
            .when_some(self.sheet.as_ref(), |el, sheet| {
                el.child(self.sheet_view(sheet, size, p, cx))
            })
    }
}

impl Overlay {
    fn picker(&self, picker: &Picker, frozen: &Arc<FrozenOutput>, p: Palette, size: Pt, cx: &mut Context<Self>) -> Div {
        let selected = picker.selection();
        let (width, height) = (size.x, size.y);
        let view = picker.target.lasso_view(size);
        let (l, t, r, b) = match selected {
            Some(Selection::Display) => (0., 0., width, height),
            Some(
                Selection::Window {
                    top_left: start,
                    bottom_right: end,
                }
                | Selection::Region { start, end },
            ) => view.bounds(Region { start, end }),
            None => (0., 0., 0., 0.),
        };
        let pixels = selected.and_then(|s| frozen.pixel_rect(s));
        let corner = picker.crosshair();
        let pointer = view.screen(corner);
        let center = frozen.pixel_at(corner);
        let aiming = matches!(picker.mode, Mode::Smart | Mode::Region);
        let dimensions = pixels
            .filter(|_| picker.dragging() || matches!(selected, Some(Selection::Window { .. })))
            .map(|bounds| format!("{} × {} px", bounds.width, bounds.height));
        let label = dimensions
            .clone()
            .unwrap_or_else(|| format!("{}, {}", center.0, center.1));
        let right = if picker.dragging() || self.model.read(cx).screenshots.recent().is_empty() {
            width - 4.
        } else if recent::shows_thumbnails(size, self.model.read(cx).screenshots.recent().len(), p) {
            width - 104.
        } else {
            width - f32::from(p.grow(104.))
        };
        let tight = width < f32::from(p.grow(258.));
        let pad = if tight { 5. } else { 10. };
        let font_size = p.mono.px(if tight { 11. } else { 12. });
        let line = if tight { 18. } else { READOUT_LINE };
        let label_width = 2. * (pad + 1.) + label.chars().count() as f32 * f32::from(font_size) * 0.65;
        let label_x = if pointer.x + 16. + label_width < right {
            pointer.x + 16.
        } else {
            (pointer.x - 16. - label_width).clamp(4., (right - label_width).max(4.))
        };
        let pointer_y = pointer.y;
        let taller = f32::from(p.grow(line)) - line;
        let tools = taller_tools(p);
        let label_y = if picker.dragging() && matches!(selected, Some(Selection::Region { .. })) {
            if b + 44. + taller <= height && (pointer_y >= t.midpoint(b) || t < 44. + taller) {
                b + 8.
            } else if t >= 44. + taller {
                t - 40. - taller
            } else if pointer_y < height * 0.5 {
                (height - 36. - taller).max(4.)
            } else {
                4.
            }
        } else {
            let top = if picker.tools_at_top { 86. + tools } else { 4. };
            let bottom = (height - taller - if picker.tools_at_top { 38. } else { 120. + tools }).max(top);
            if pointer_y + 18. > bottom {
                (pointer_y - 44. - taller).clamp(top, bottom)
            } else {
                (pointer_y + 18.).max(top)
            }
        };
        div()
            .size_full()
            .relative()
            .cursor(CursorStyle::Crosshair)
            .child(
                img(self.preview.clone())
                    .absolute()
                    .size_full()
                    .object_fit(ObjectFit::Fill),
            )
            .children(
                [
                    (0., 0., width, t),
                    (0., b, width, height - b),
                    (0., t, l, b - t),
                    (r, t, width - r, b - t),
                ]
                .into_iter()
                .map(|(x, y, w, h)| rect(x, y, w, h).bg(rgba(0x080d127a))),
            )
            .when(pixels.is_some(), |d| {
                d.children(picture_edge(
                    Pt::from_xy(l, t),
                    Pt::from_xy(r - l, b - t),
                    p.accent,
                    p.canvas,
                    false,
                ))
            })
            .when(self.sheet.is_none() && aiming, |d| {
                let unit = frozen.pixel_size();
                let sample = (f64::from(center.0) * unit.0, f64::from(center.1) * unit.1);
                d.child(precision::guides(view.screen(sample)))
            })
            .when(
                self.sheet.is_none() && picker.loupe.scale().is_none() && (aiming || dimensions.is_some()),
                |d| {
                    d.child(
                        div()
                            .absolute()
                            .id("selection-dimensions")
                            .debug_selector(|| {
                                if dimensions.is_some() {
                                    "Selection dimensions".to_owned()
                                } else {
                                    "Pointer coordinates".to_owned()
                                }
                            })
                            .role(Role::Status)
                            .aria_label(label.clone())
                            .truncate()
                            .left(px(label_x))
                            .top(px(label_y))
                            .max_w(px((right - label_x).max(1.)))
                            .px(px(pad))
                            .py(px(5.))
                            .rounded(px(6.))
                            .bg(rgb(p.canvas))
                            .text_color(rgb(p.text))
                            .border_1()
                            .border_color(rgb(p.line))
                            .font(p.mono.font())
                            .text_size(font_size)
                            .line_height(p.mono.line(line))
                            .child(label),
                    )
                },
            )
            .when(self.sheet.is_none() && !picker.dragging(), |d| {
                d.child(self.selection_tools(picker, size, pixels, p, cx))
                    .children(self.recent_strip(picker, size, p, cx))
            })
            .when(self.sheet.is_none(), |d| {
                d.when_some(picker.loupe.scale(), |d, scale| {
                    d.child(precision::loupe(frozen, pointer, size, center, dimensions, scale, p))
                })
            })
    }

    fn editor(&self, editor: &Editor, p: Palette, size: Pt, cx: &mut Context<Self>) -> Div {
        let viewport = editor.viewport(canvas(size, p.text_size()));
        let image_size = viewport.size();
        let origin = viewport.origin;
        let cursor = match editor.tool {
            _ if editor.panning() => CursorStyle::ClosedHand,
            Tool::Select => CursorStyle::Arrow,
            Tool::Text => CursorStyle::IBeam,
            _ => CursorStyle::Crosshair,
        };
        div()
            .size_full()
            .relative()
            .bg(rgb(p.surface))
            .cursor(cursor)
            .child(
                rect(origin.x, origin.y, image_size.x, image_size.y)
                    .shadow_lg()
                    .child(img(self.preview.clone()).size_full().object_fit(ObjectFit::Fill)),
            )
            .children(outlines(editor, viewport, p))
            .when(self.sheet.is_none(), |el| self.editor_controls(el, editor, size, p, cx))
    }
}

fn outlines(editor: &Editor, viewport: Viewport, p: Palette) -> Vec<Div> {
    let mut items = Vec::new();
    if let Some(band) = editor.band() {
        let c = band.area;
        let at = viewport.screen(Pt::from_xy(c.x as f32, c.y as f32));
        let (width, height) = (c.width as f32 * viewport.scale, c.height as f32 * viewport.scale);
        let color = if band.insert { p.accent } else { p.danger };
        items.push(rect(at.x, at.y, width, height).bg(rgba((color << 8) | 70)));
        items.extend(picture_edge(at, Pt::from_xy(width, height), color, p.canvas, true));
    }
    let selected = editor.selected.and_then(|i| editor.picture().layers.get(i));
    let area = editor.crop_box().or_else(|| {
        selected
            .filter(|mark| !matches!(mark.shape, Shape::Line | Shape::Arrow(_)))?
            .bounds()
    });
    if let Some(area) = area {
        let a = viewport.screen(Pt::from_xy(area.left(), area.top()));
        let b = viewport.screen(Pt::from_xy(area.right(), area.bottom()));
        items.extend(picture_edge(a, b - a, p.accent, p.canvas, true));
    }
    if editor.tool == Tool::Select && selected.is_none() && area.is_none() {
        items.extend(picture_edge(viewport.origin, viewport.size(), p.line, p.canvas, true));
        for (at, _) in editor.crop_handles(viewport) {
            items.push(
                rect(at.x - 4., at.y - 4., 8., 8.)
                    .bg(rgb(p.canvas))
                    .rounded(px(2.))
                    .border_1()
                    .border_color(rgb(p.accent)),
            );
        }
    }
    for point in editor.handles() {
        let at = viewport.screen(point);
        items.push(
            rect(at.x - 5., at.y - 5., 10., 10.)
                .bg(rgb(p.canvas))
                .rounded(px(3.))
                .border_2()
                .border_color(rgb(p.accent)),
        );
    }
    items
}
