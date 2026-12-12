// SPDX-License-Identifier: MIT
use gpui::{prelude::*, *};
use tiny_skia::Point as Pt;

use super::{
    Output, Overlay, Screen,
    document::{Arrow, Shape, Spotlight},
    editor::{COLORS, Editor, TOOLS, Tool, Viewport},
    input::{Action, window_size},
    picker::{Mode, Picker},
};
use crate::{
    capture::{FrozenOutput, Selection},
    theme::Palette,
    ui::{Close, Open, icon, palette_keycap},
};

fn rect(x: f32, y: f32, width: f32, height: f32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(width)).h(px(height))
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

fn separator(p: Palette) -> Div {
    div().mx(px(4.)).w(px(1.)).h(px(20.)).bg(rgb(p.line))
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, p: Palette, selected: bool) -> Stateful<Div> {
    let label = label.into();
    div()
        .id(id)
        .debug_selector(|| label.to_string())
        .role(Role::Button)
        .aria_label(label)
        .aria_selected(selected)
        .h(px(32.))
        .px(px(9.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .font_weight(FontWeight::SEMIBOLD)
        .cursor_pointer()
        .when(selected, |d| d.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
        .when(!selected, |d| d.hover(move |d| d.bg(rgb(p.surface_elevated))))
}

struct Tip(String, Palette);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.1;
        div()
            .px(px(9.))
            .py(px(5.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .rounded(px(6.))
            .text_color(rgb(p.text))
            .text_size(px(12.))
            .child(self.0.clone())
    }
}

fn hint(d: Stateful<Div>, label: String, p: Palette) -> Stateful<Div> {
    d.tooltip(move |_, cx| cx.new(|_| Tip(label.clone(), p)).into())
}

impl Render for Overlay {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let size = window_size(w);
        let content = match &self.screen {
            Screen::Pick(picker, frozen) => self.picker(picker, frozen, p, size, cx),
            Screen::Edit(editor) => self.editor(editor, p, size, cx),
        };
        div()
            .id("screenshot")
            .size_full()
            .relative()
            .overflow_hidden()
            .font_family(crowbar_ui::FONT_UI)
            .text_size(px(13.))
            .text_color(rgb(p.text))
            .track_focus(&self.focus)
            .key_context("Screenshot")
            .on_action(cx.listener(|s, _: &Close, w, cx| s.escape(w, cx)))
            .on_action(cx.listener(|s, _: &Open, w, cx| s.enter(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_any_mouse_down(cx.listener(Self::down))
            .on_mouse_move(cx.listener(|s, e: &MouseMoveEvent, w, cx| s.motion(e.position, e.modifiers, None, w, cx)))
            .capture_any_mouse_up(cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release))
            .on_mouse_up_out(MouseButton::Middle, cx.listener(Self::release))
            .on_scroll(cx.listener(Self::wheel))
            .child(content)
            .when(self.help, |d| {
                d.child(shortcuts(matches!(self.screen, Screen::Edit(_)), size, p, cx))
            })
            .when_some(
                if self.busy {
                    Some("Preparing screenshot…")
                } else {
                    self.error
                },
                |d, message| d.child(strip(true).top(px(78.)).child(card(p).px(px(14.)).child(message))),
            )
    }
}

impl Overlay {
    fn picker(&self, picker: &Picker, frozen: &FrozenOutput, p: Palette, size: Pt, cx: &mut Context<Self>) -> Div {
        let selected = picker.selection();
        let (width, height) = (size.x, size.y);
        let sx = width / picker.target.width as f32;
        let sy = height / picker.target.height as f32;
        let (l, t, r, b) = match selected {
            Some(Selection::Display) => (0., 0., width, height),
            Some(
                Selection::Window {
                    top_left: start,
                    bottom_right: end,
                }
                | Selection::Region { start, end },
            ) => (
                (start.0.min(end.0) as f32 * sx).clamp(0., width),
                (start.1.min(end.1) as f32 * sy).clamp(0., height),
                (start.0.max(end.0) as f32 * sx).clamp(0., width),
                (start.1.max(end.1) as f32 * sy).clamp(0., height),
            ),
            None => (0., 0., 0., 0.),
        };
        let pixels = selected.and_then(|s| frozen.pixel_rect(s));
        let label = pixels.map_or_else(
            || "Drag to select".into(),
            |bounds| {
                let prefix = match selected {
                    Some(Selection::Display) => "Display · ",
                    Some(Selection::Window { .. }) => "Window · ",
                    _ => "",
                };
                format!("{prefix}{} × {} px", bounds.width, bounds.height)
            },
        );
        let label_x = (picker.pointer.0 as f32 * sx + 16.).min(width - 202.).max(8.);
        let label_y = if picker.pointer.1 as f32 * sy > height - 60. {
            picker.pointer.1 as f32 * sy - 44.
        } else {
            picker.pointer.1 as f32 * sy + 18.
        };
        let modes = [
            (Mode::Smart, "Smart"),
            (Mode::Region, "Region"),
            (Mode::Window, "Window"),
            (Mode::Display, "Display"),
        ];
        let controls = panel(p)
            .flex_wrap()
            .max_w(px((width - 16.).max(1.)))
            .on_mouse_move(|_, _, cx| cx.stop_propagation())
            .children(modes.into_iter().map(|(mode, name)| {
                button(name, name, p, picker.mode == mode)
                    .child(name)
                    .on_click(cx.listener(move |s, _, _, cx| {
                        if !s.busy
                            && let Screen::Pick(picker, _) = &mut s.screen
                        {
                            picker.set_mode(mode);
                            cx.notify();
                        }
                    }))
            }))
            .child(separator(p))
            .child(
                button("aspect", "Region aspect ratio", p, false)
                    .child(picker.aspect.label())
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !s.busy
                            && let Screen::Pick(picker, _) = &mut s.screen
                        {
                            picker.aspect.cycle(false);
                            cx.notify();
                        }
                    })),
            )
            .child(
                button("annotate", "Edit before saving", p, picker.annotate)
                    .child(icon("pencil", if picker.annotate { p.on_accent } else { p.muted }, 16.))
                    .child(if picker.annotate {
                        "Edit first ✓"
                    } else {
                        "Edit first"
                    })
                    .on_click(cx.listener(|s, _, _, cx| {
                        if !s.busy
                            && let Screen::Pick(picker, _) = &mut s.screen
                        {
                            picker.annotate = !picker.annotate;
                            cx.notify();
                        }
                    })),
            )
            .child(separator(p))
            .when(picker.mode != Mode::Smart, |d| {
                d.child(
                    button("capture-confirm", "Capture", p, false)
                        .text_color(rgb(p.accent))
                        .child("Capture")
                        .on_click(cx.listener(|s, _, w, cx| s.enter(w, cx))),
                )
            })
            .child(help_button(self.help, p, cx))
            .child(
                button("capture-cancel", "Cancel", p, false)
                    .child("Cancel")
                    .on_click(cx.listener(|s, _, w, cx| s.discard(w, cx))),
            );
        let guide = match picker.mode {
            Mode::Smart => "Drag a region, click a window, or click open space for the display",
            Mode::Region => "Drag a region, then press Enter",
            Mode::Window => "Click a window or use the arrow keys and Enter",
            Mode::Display => "Click or press Enter to capture the display",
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
                d.child(rect(l, t, r - l, b - t).border_2().border_color(rgb(p.accent)))
            })
            .when(!picker.dragging(), |d| {
                d.child(strip(true).child(controls)).child(
                    strip(false).child(
                        card(p)
                            .px(px(12.))
                            .gap(px(8.))
                            .max_w(px((width - 16.).max(1.)))
                            .child(guide)
                            .when(width > 760., |d| {
                                d.child(separator(p))
                                    .child(palette_keycap("E", p))
                                    .child("Edit first")
                                    .child(palette_keycap("Tab", p))
                                    .child("Ratio")
                            }),
                    ),
                )
            })
            .when(picker.dragging() || (label_y > 68. && label_y < height - 96.), |d| {
                d.child(
                    div()
                        .absolute()
                        .left(px(label_x))
                        .top(px(label_y))
                        .px(px(10.))
                        .py(px(5.))
                        .rounded(px(6.))
                        .bg(rgb(p.canvas))
                        .text_color(rgb(p.text))
                        .border_1()
                        .border_color(rgb(p.line))
                        .font_family(crowbar_ui::FONT_MONO)
                        .text_size(px(12.))
                        .child(label),
                )
            })
    }

    fn editor(&self, editor: &Editor, p: Palette, size: Pt, cx: &mut Context<Self>) -> Div {
        let viewport = editor.viewport(size);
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
            .bg(rgba(0x080d12ca))
            .cursor(cursor)
            .child(
                rect(origin.x, origin.y, image_size.x, image_size.y)
                    .shadow_lg()
                    .child(img(self.preview.clone()).size_full().object_fit(ObjectFit::Fill)),
            )
            .children(outlines(editor, viewport, p))
            .child(strip(true).child(self.tools(editor, p, size, cx)))
            .child(strip(false).child(self.outputs(editor, p, size, cx)))
            .when_some(editor.label.as_ref(), |d, label| {
                let at = viewport.screen(label.point);
                let width = 360f32.min(size.x - 24.).max(1.);
                d.child(
                    rect(
                        at.x.clamp(12., (size.x - width - 12.).max(12.)),
                        at.y.clamp(12., (size.y - 64.).max(12.)),
                        width,
                        42.,
                    )
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(label.input.clone()),
                )
            })
    }

    fn tools(&self, editor: &Editor, p: Palette, size: Pt, cx: &mut Context<Self>) -> Div {
        let compact = size.x < 760.;
        let controls = panel(p)
            .flex_wrap()
            .max_w(px((size.x - 16.).max(1.)))
            .children(TOOLS.into_iter().map(|(tool, label, shortcut)| {
                let name = match tool {
                    Tool::Select => "pointer",
                    Tool::Arrow => "arrow",
                    Tool::Line => "line",
                    Tool::Pen => "pencil",
                    Tool::Highlighter => "highlight",
                    Tool::Number => "number",
                    Tool::Rectangle => "rectangle",
                    Tool::Ellipse => "ellipse",
                    Tool::Spotlight => "spotlight",
                    Tool::Redact => "redact",
                    Tool::Text => "text",
                    Tool::Crop => "crop",
                    Tool::Cut if editor.insert => "plus",
                    Tool::Cut => "cut",
                    Tool::Sample => "sample",
                };
                let selected = editor.tool == tool;
                let d = button(label, label, p, selected)
                    .px_0()
                    .w(px(if compact { 28. } else { 34. }))
                    .aria_keyshortcuts(shortcut)
                    .child(icon(name, if selected { p.on_accent } else { p.text }, 18.))
                    .on_click(cx.listener(move |s, _, w, cx| s.action(Action::Choose(tool), w, cx)));
                hint(d, format!("{label}  ·  {}", shortcut.to_uppercase()), p)
            }))
            .child(separator(p))
            .children(
                [
                    ("undo", "Undo", "Ctrl+Z", editor.document.can_undo(), Action::Undo),
                    ("redo", "Redo", "Ctrl+Shift+Z", editor.document.can_redo(), Action::Redo),
                ]
                .into_iter()
                .map(|(name, label, key, enabled, action)| {
                    let d = button(name, label, p, false)
                        .px_0()
                        .w(px(32.))
                        .aria_disabled(!enabled)
                        .child(icon(name, p.text, 18.))
                        .when(!enabled, |d| d.opacity(0.4))
                        .when(enabled, |d| {
                            d.on_click(cx.listener(move |s, _, w, cx| s.action(action, w, cx)))
                        });
                    hint(d, format!("{label}  ·  {key}"), p)
                }),
            )
            .child(help_button(self.help, p, cx));
        let crop = editor.picture().crop;
        controls.when(!compact, |d| {
            d.child(separator(p)).child(
                button("screenshot-fit", "Fit to screen", p, false)
                    .font_family(crowbar_ui::FONT_MONO)
                    .text_color(rgb(p.muted))
                    .text_size(px(12.))
                    .child(format!("{} × {}", crop.width, crop.height))
                    .on_click(cx.listener(|s, _, w, cx| s.action(Action::Fit, w, cx))),
            )
        })
    }

    fn outputs(&self, editor: &Editor, p: Palette, size: Pt, cx: &mut Context<Self>) -> Div {
        let label = if let Some(label) = &editor.label {
            if label.pill { "Text · Pill" } else { "Text" }
        } else if editor.selected.is_some() {
            "Selected"
        } else {
            match editor.tool {
                Tool::Arrow => match editor.arrow {
                    Arrow::Standard => "Arrow",
                    Arrow::Pointed => "Pointed",
                    Arrow::Curved => "Curved",
                    Arrow::Double => "Double",
                },
                Tool::Ellipse | Tool::Rectangle if editor.filled => "Filled",
                Tool::Text if editor.pill => "Text · Pill",
                Tool::Cut if editor.insert => "Insert",
                Tool::Redact if editor.mosaic => "Mosaic",
                Tool::Spotlight => match editor.spotlight {
                    Spotlight::Ellipse => "Oval",
                    Spotlight::Rectangle => "Box",
                    Spotlight::Rounded => "Rounded",
                },
                tool => TOOLS
                    .iter()
                    .find(|(t, _, _)| *t == tool)
                    .map_or("", |(_, name, _)| name),
            }
        };
        panel(p)
            .flex_wrap()
            .max_w(px((size.x - 16.).max(1.)))
            .when(size.x > 800., |d| d.child(div().w(px(80.)).pl(px(6.)).child(label)))
            .children(
                COLORS
                    .into_iter()
                    .chain(editor.custom_color())
                    .enumerate()
                    .map(|(index, color)| {
                        let selected = editor.current_color() == color;
                        let name = if index == COLORS.len() {
                            "Sampled color".into()
                        } else {
                            format!("Color {}", index + 1)
                        };
                        button(("ink", index), name, p, false)
                            .aria_selected(selected)
                            .w(px(26.))
                            .px_0()
                            .child(
                                div()
                                    .size(px(22.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(rgb(if selected { p.accent } else { p.line }))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .bg(rgb(color))
                                    .when(selected, |d| {
                                        d.child(icon(
                                            "check",
                                            if crowbar_theme::contrast_ratio(color, 0) > 4.5 {
                                                0
                                            } else {
                                                0xffffff
                                            },
                                            14.,
                                        ))
                                    }),
                            )
                            .on_click(cx.listener(move |s, _, w, cx| s.action(Action::Color(color), w, cx)))
                    }),
            )
            .child(separator(p))
            .child(
                button("smaller", "Decrease size", p, false)
                    .child("−")
                    .on_click(cx.listener(|s, _, w, cx| s.action(Action::Size(false), w, cx))),
            )
            .child(
                div()
                    .text_color(rgb(p.muted))
                    .text_size(px(12.))
                    .child(if editor.selected.is_some() {
                        "Size".into()
                    } else {
                        let width = editor.label.as_ref().map_or(editor.width, |label| label.width);
                        format!("{width:.1} px")
                    }),
            )
            .child(
                button("larger", "Increase size", p, false)
                    .child("+")
                    .on_click(cx.listener(|s, _, w, cx| s.action(Action::Size(true), w, cx))),
            )
            .child(separator(p))
            .child(
                button("discard", "Cancel", p, false)
                    .child("Cancel")
                    .on_click(cx.listener(|s, _, w, cx| s.discard(w, cx))),
            )
            .children(
                [
                    ("Copy", Output::Copy),
                    ("Save", Output::Save),
                    ("Copy and save", Output::Both),
                ]
                .into_iter()
                .map(|(label, output)| {
                    button(label, label, p, output == Output::Both)
                        .child(label)
                        .on_click(cx.listener(move |s, _, w, cx| s.action(Action::Export(output), w, cx)))
                }),
            )
    }
}

fn outlines(editor: &Editor, viewport: Viewport, p: Palette) -> Vec<Div> {
    let mut items = Vec::new();
    if let Some(band) = editor.band() {
        let c = band.area;
        let at = viewport.screen(Pt::from_xy(c.x as f32, c.y as f32));
        let (width, height) = (c.width as f32 * viewport.scale, c.height as f32 * viewport.scale);
        let color = if band.insert { p.accent } else { 0xff375f };
        items.push(
            rect(at.x, at.y, width, height)
                .bg(rgba((color << 8) | 70))
                .border_dashed()
                .border_2()
                .border_color(rgb(color)),
        );
        items.push(
            rect(at.x + width / 2. - 60., at.y + height / 2. - 13., 120., 26.)
                .rounded(px(5.))
                .bg(rgb(p.canvas))
                .flex()
                .items_center()
                .justify_center()
                .child(if band.insert { "Insert strip" } else { "Cut strip" }),
        );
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
        if editor.crop_box().is_some() {
            items.push(
                rect(a.x, if a.y < 136. { a.y + 8. } else { a.y - 30. }, 134., 26.)
                    .rounded(px(5.))
                    .bg(rgb(p.canvas))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(format!("{} × {} px", area.width(), area.height())),
            );
        }
        items.push(
            rect(a.x, a.y, b.x - a.x, b.y - a.y)
                .border_2()
                .border_dashed()
                .border_color(rgb(p.accent)),
        );
    }
    if editor.tool == Tool::Select && selected.is_none() && area.is_none() {
        let extent = viewport.size();
        items.push(
            rect(viewport.origin.x, viewport.origin.y, extent.x, extent.y)
                .border_dashed()
                .border_1()
                .border_color(rgb(p.line)),
        );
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

fn help_button(active: bool, p: Palette, cx: &mut Context<Overlay>) -> Stateful<Div> {
    button("screenshot-help", "Shortcuts", p, active)
        .aria_keyshortcuts("?")
        .child("?")
        .on_click(cx.listener(|s, _, _, cx| {
            s.help = !s.help;
            cx.notify();
        }))
}

fn shortcuts(edit: bool, size: Pt, p: Palette, cx: &mut Context<Overlay>) -> Div {
    let rows: &[(&str, &str)] = if edit {
        &[
            ("V", "Select and move"),
            ("A · L", "Arrow and line"),
            ("F · H", "Pen and highlighter"),
            ("C · T", "Number and text"),
            ("R · E", "Rectangle and ellipse"),
            ("S · D", "Spotlight and redact"),
            ("K · I", "Crop and sample color"),
            ("X · Ctrl+X", "Cut or insert a strip"),
            ("1–8", "Choose color"),
            ("Repeat tool", "Cycle style or fill"),
            ("Shift · Alt", "Constrain or draw from center"),
            ("Alt+D", "Duplicate selected layer"),
            ("Delete", "Remove selected layer"),
            ("Ctrl+Z · Y", "Undo and redo"),
            ("+ · − · 0", "Zoom in, out, and fit"),
            ("Ctrl+C · S", "Copy or save"),
            ("Enter", "Copy and save or edit text"),
        ]
    } else {
        &[
            ("Drag", "Capture a region"),
            ("Click", "Capture window or display"),
            ("E · A", "Edit before saving"),
            ("Tab", "Cycle aspect ratio"),
            ("R", "Restore region or draw one"),
            ("W", "Choose window with arrows"),
            ("Ctrl+A", "Capture the display"),
            ("Esc", "Cancel"),
        ]
    };
    div()
        .absolute()
        .left(px(16.))
        .bottom(px(if size.x < 760. { 112. } else { 80. }))
        .child(
            panel(p)
                .flex_col()
                .items_start()
                .w(px((size.x - 32.).clamp(1., 324.)))
                .p(px(12.))
                .child(
                    button("close-help", "Hide shortcuts", p, false)
                        .w_full()
                        .justify_between()
                        .child("Shortcuts")
                        .child(icon("close", p.muted, 14.))
                        .on_click(cx.listener(|s, _, _, cx| {
                            s.help = false;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .id("shortcut-list")
                        .w_full()
                        .max_h(px((size.y - 280.).max(52.)))
                        .overflow_y_scroll()
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .children(rows.iter().map(|&(key, text)| {
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .py(px(3.))
                                .gap(px(8.))
                                .child(palette_keycap(key, p))
                                .child(text)
                        })),
                ),
        )
}
