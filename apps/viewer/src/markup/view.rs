// SPDX-License-Identifier: MIT
use super::*;
use crowbar_markup::{COLORS, TOOLS};
use crowbar_ui::{ButtonLabel, ButtonVariant, Icon, button};
use gpui::{Div, Role, Stateful};

fn icon(tool: Tool) -> Icon {
    match tool {
        Tool::Select => Icon::Pointer,
        Tool::Arrow => Icon::ArrowRight,
        Tool::Line => Icon::Line,
        Tool::Pen => Icon::Pencil,
        Tool::Highlighter => Icon::Highlight,
        Tool::Number => Icon::Number,
        Tool::Rectangle => Icon::Rectangle,
        Tool::Ellipse => Icon::Ellipse,
        Tool::Spotlight => Icon::Spotlight,
        Tool::Redact => Icon::Redact,
        Tool::Text => Icon::Text,
        Tool::Crop => Icon::Crop,
        Tool::Cut => Icon::Cut,
        Tool::Sample => Icon::Sample,
    }
}

fn rect(at: Pt, size: Pt) -> Div {
    div()
        .absolute()
        .left(px(at.x))
        .top(px(at.y))
        .w(px(size.x))
        .h(px(size.y))
}

fn outlines(m: &Markup, view: Viewport, p: UiPalette) -> Vec<Div> {
    let mut elements = Vec::new();
    let editor = &m.editor;
    let crop = m.selection().or_else(|| editor.band().map(|b| b.area));
    let area = crop
        .map(|r| {
            let a = Pt::from_xy(r.x as f32, r.y as f32);
            (a, a + Pt::from_xy(r.width as f32, r.height as f32))
        })
        .or_else(|| {
            let bounds = editor
                .crop_box()
                .or_else(|| editor.picture().layers.get(editor.selected?)?.bounds())?;
            Some((
                Pt::from_xy(bounds.left(), bounds.top()),
                Pt::from_xy(bounds.right(), bounds.bottom()),
            ))
        });
    if let Some((a, b)) = area {
        let (a, b) = (view.screen(a), view.screen(b));
        let offset = Pt::from_xy(1., 1.);
        elements.push(
            rect(a - offset, b - a + offset + offset)
                .border_1()
                .border_color(rgb(p.canvas)),
        );
        elements.push(rect(a, b - a).border_1().border_dashed().border_color(rgb(p.accent)));
    }
    if !m.lasso {
        let handles = editor
            .handles()
            .into_iter()
            .map(|pt| view.screen(pt))
            .chain(editor.crop_handles(view).into_iter().map(|(pt, _)| pt));
        for handle in handles {
            elements.push(
                rect(handle - Pt::from_xy(4., 4.), Pt::from_xy(8., 8.))
                    .bg(rgb(p.accent))
                    .border_1()
                    .border_color(rgb(p.canvas))
                    .rounded_full(),
            );
        }
    }
    elements
}

impl Viewer {
    fn markup_button(&self, name: &'static str, w: &Window) -> Stateful<Div> {
        button(name, None, name, self.palette, w, ButtonVariant::Ghost, !self.busy)
            .h(self.palette.grow(32.))
            .px(px(8.))
            .rounded(px(7.))
            .whitespace_nowrap()
            .flex_none()
    }

    fn markup_tools(&self, m: &Markup, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let enabled = !self.busy && m.discard.is_none() && m.editor.label.is_none();
        let toolbar = div()
            .flex()
            .flex_none()
            .items_center()
            .justify_center()
            .gap(px(3.))
            .h(p.grow(TOOLS_HEIGHT))
            .bg(rgb(p.surface));
        if m.discard.is_some() {
            return toolbar;
        }
        if let Some(label) = &m.editor.label {
            return toolbar
                .child(div().w(px(360.)).child(label.input.clone()))
                .child(
                    self.markup_button("Cancel label", w)
                        .on_click(cx.listener(|s, _, w, cx| s.finish_label(false, w, cx))),
                )
                .child(
                    self.markup_button("Finish label", w)
                        .on_click(cx.listener(|s, _, w, cx| s.finish_label(true, w, cx))),
                );
        }
        toolbar
            .child(
                self.markup_button("Select area", w)
                    .aria_keyshortcuts("Control+Shift+L")
                    .aria_toggled(m.lasso.into())
                    .when(m.lasso, |b| b.bg(rgb(p.surface_elevated)))
                    .when(enabled, |b| {
                        b.on_click(cx.listener(|s, _, _, cx| s.pick_tool(None, cx)))
                    }),
            )
            .children(TOOLS.map(|tool| {
                let (name, key) = tool.details();
                let selected = !m.lasso && m.editor.tool == tool;
                button(
                    name,
                    None,
                    ButtonLabel::icon(icon(tool), name),
                    p,
                    w,
                    ButtonVariant::Ghost,
                    enabled,
                )
                .size(px(32.))
                .px_0()
                .rounded(px(7.))
                .aria_keyshortcuts(key)
                .aria_toggled(selected.into())
                .when(selected, |b| b.bg(rgb(p.surface_elevated)).border_color(rgb(p.accent)))
                .tooltip(move |w, cx| {
                    gpui_component::tooltip::Tooltip::new(format!("{} · {}", name, key.to_uppercase())).build(w, cx)
                })
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |s, _, _, cx| s.pick_tool(Some(tool), cx)))
                })
            }))
            .children(
                [(false, "Undo", Icon::Undo), (true, "Redo", Icon::Redo)].map(|(redo, name, icon)| {
                    let available = enabled
                        && if redo {
                            m.editor.document.can_redo()
                        } else {
                            m.editor.document.can_undo()
                        };
                    button(
                        name,
                        None,
                        ButtonLabel::icon(icon, name),
                        p,
                        w,
                        ButtonVariant::Ghost,
                        available,
                    )
                    .aria_keyshortcuts(if redo { "Control+Shift+Z" } else { "Control+Z" })
                    .size(px(32.))
                    .px_0()
                    .when(available, |b| {
                        b.on_click(cx.listener(move |s, _, _, cx| {
                            if let Some(m) = &mut s.markup {
                                m.editor.history(redo);
                                m.region = None;
                                s.redraw_markup(cx);
                            }
                        }))
                    })
                }),
            )
    }

    fn markup_footer(&self, m: &Markup, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let row = div()
            .id("markup-footer")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(4.))
            .px(px(12.))
            .h(p.grow(FOOT_HEIGHT))
            .bg(rgb(p.surface));
        if m.discard.is_some() {
            return row
                .role(Role::AlertDialog)
                .aria_label("Discard these edits?")
                .justify_center()
                .child("Discard these edits?")
                .child(
                    self.markup_button("Keep editing", w)
                        .on_click(cx.listener(|s, _, w, cx| s.dismiss_markup(w, cx))),
                )
                .child(
                    self.markup_button("Discard", w)
                        .on_click(cx.listener(|s, _, w, cx| s.discard_edits(w, cx))),
                );
        }
        let status = if self.busy {
            "Finishing the picture…".into()
        } else if !self.status.is_empty() {
            self.status.clone()
        } else if m.lasso {
            if let Some(area) = m.native_selection().or_else(|| m.selection()) {
                format!("{} × {} · Enter to ask", area.width, area.height)
            } else {
                "Drag to ask · Arrows move · Shift resizes".into()
            }
        } else {
            format!("{} · {:.0} px", m.editor.tool.details().0, m.editor.width)
        };
        row.when(!m.lasso, |row| {
            row.children(COLORS.into_iter().enumerate().map(|(i, color)| {
                div()
                    .id(("ink", i))
                    .role(Role::Button)
                    .aria_label(format!("Color {} · #{color:06X}", i + 1))
                    .aria_selected(m.editor.current_color() == color)
                    .aria_disabled(self.busy)
                    .aria_keyshortcuts((i + 1).to_string())
                    .size(px(22.))
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(rgb(if m.editor.current_color() == color {
                        p.focus
                    } else {
                        p.line
                    }))
                    .bg(rgb(color))
                    .cursor_pointer()
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.busy
                            && let Some(m) = &mut s.markup
                        {
                            m.editor.color(color);
                            s.redraw_markup(cx);
                        }
                    }))
            }))
        })
        .child(
            div()
                .id("markup-status")
                .role(Role::Status)
                .aria_label(status.clone())
                .flex_1()
                .min_w_0()
                .truncate()
                .ml(px(8.))
                .text_color(rgb(p.muted))
                .child(status),
        )
        .child(
            self.markup_button("Cancel", w)
                .aria_keyshortcuts("Escape")
                .on_click(cx.listener(|s, _, w, cx| s.dismiss_markup(w, cx))),
        )
        .when(m.editor.label.is_none(), |row| {
            row.child(
                self.markup_button("Save copy…", w)
                    .aria_keyshortcuts("Control+S")
                    .on_click(cx.listener(|s, _, w, cx| s.save_copy(w, cx))),
            )
            .child(
                button(
                    "theme-copy",
                    None,
                    if w.viewport_size().width >= px(720.) {
                        ButtonLabel::leading(Icon::Palette, "Create theme…")
                    } else {
                        ButtonLabel::icon(Icon::Palette, "Create theme…")
                    },
                    p,
                    w,
                    ButtonVariant::Ghost,
                    !self.busy,
                )
                .h(p.grow(32.))
                .px(px(8.))
                .rounded(px(7.))
                .flex_none()
                .aria_label("Save a copy and create a theme in Theme Studio")
                .aria_keyshortcuts("Control+Shift+P")
                .on_click(cx.listener(|s, _, w, cx| s.save_picture(true, w, cx))),
            )
            .child(
                self.markup_button("Ask Agent", w)
                    .aria_keyshortcuts("Control+Shift+A")
                    .on_click(cx.listener(|s, _, _, cx| s.ask_markup(cx))),
            )
        })
    }

    pub(crate) fn render_markup(&self, m: &Markup, w: &Window, cx: &mut Context<Self>) -> AnyElement {
        let p = self.palette;
        let weak = cx.weak_entity();
        let controls = crowbar_ui::window_controls(p, w, move |w, cx| {
            if weak.update(cx, |s, cx| s.may_close(w, cx)).unwrap_or(true) {
                w.remove_window();
            }
        });
        let mut viewport = m.editor.viewport(canvas(w, p));
        viewport.origin.y -= canvas_top(w, p);
        let picture = rect(viewport.origin, viewport.size())
            .id("markup-picture")
            .role(Role::Image)
            .aria_label("Markup preview")
            .aria_disabled(self.busy || m.discard.is_some() || m.editor.label.is_some())
            .child(img(m.preview.clone()).size_full().object_fit(ObjectFit::Contain));
        let surface = div()
            .relative()
            .flex_1()
            .min_h_0()
            .overflow_hidden()
            .child(picture)
            .children(outlines(m, viewport, p))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::markup_down))
            .on_mouse_move(cx.listener(Self::markup_motion))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::markup_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::markup_up));
        div()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .font(p.interface.font())
            .text_size(p.interface.px(13.))
            .key_context("ViewerMarkup")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::markup_key))
            .child(crowbar_ui::titlebar(
                "Markup",
                controls.focus(&self.window_controls_focus),
                p,
            ))
            .child(self.markup_tools(m, w, cx))
            .child(surface)
            .child(self.markup_footer(m, w, cx))
            .into_any_element()
    }
}
