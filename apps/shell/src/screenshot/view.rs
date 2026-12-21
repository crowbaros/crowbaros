// SPDX-License-Identifier: MIT
mod edit;
mod menus;
mod recent;
mod sheets;

use crowbar_markup::{Point as Pt, Shape};
use gpui::{prelude::*, *};

use super::{
    Overlay, Screen, Sheet,
    editor::{Editor, Tool, Viewport, canvas},
};
use crate::{
    capture_ui::{picture_edge, rect, status, surface, window_size},
    picker::Around,
    theme::Palette,
};

impl Render for Overlay {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette(w, cx);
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
        if showing_popup {
            self.fresh.require();
        }
        let message = if self.busy {
            Some("Preparing screenshot…")
        } else if self.empty_recall.is_some() {
            Some(super::NO_RECENT)
        } else {
            self.error
        };
        surface("screenshot", p)
            .key_context("Screenshot")
            .on_key_down(cx.listener(Self::key))
            .on_modifiers_changed(cx.listener(|s, event: &ModifiersChangedEvent, _, _| {
                if let Screen::Pick(picker) = &mut s.screen {
                    picker.hold_loupe(event.modifiers.alt);
                }
            }))
            .capture_any_mouse_down(cx.listener(move |s, event: &MouseDownEvent, _, cx| {
                let stale = s.sheet.is_some() != showing_sheet;
                if s.fresh.refuses(event, stale, showing_popup) {
                    cx.stop_propagation();
                }
            }))
            .on_any_mouse_down(cx.listener(Self::down))
            .map(|el| match &self.screen {
                Screen::Pick(picker) => {
                    let around = Around {
                        aside: self.recent_strip(picker, size, p, cx),
                        status: message,
                        covered: showing_sheet,
                    };
                    el.child(picker.view(around, &self.focus, p, size, cx))
                }
                Screen::Edit(editor) => el
                    .when(!matches!(self.sheet, Some(Sheet::Edit { cursor: Some(_), .. })), |el| {
                        el.track_focus(&self.focus)
                    })
                    .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| {
                        s.motion(e.position, e.modifiers, None, w, cx);
                    }))
                    .capture_any_mouse_up(cx.listener(Self::release))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
                    .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::release))
                    .on_scroll(cx.listener(Self::wheel))
                    .child(self.editor(editor, p, size, cx))
                    .children(editing)
                    .when_some(message, |el, message| el.child(status(message, size, p))),
            })
            .when_some(self.sheet.as_ref(), |el, sheet| {
                el.child(self.sheet_view(sheet, size, p, cx))
            })
    }
}

impl Overlay {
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
