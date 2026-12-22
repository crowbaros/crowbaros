// SPDX-License-Identifier: MIT
mod toolbar;

use super::{Overlay, Palette, Pt};
use crate::{
    capture_ui::{button, card, cramped, fresh, help_button, panel, strip},
    screenshot::{
        Output,
        editor::{COLORS, Editor, EditorLayout, Tool, ToolStyle, canvas, stroke_width},
        input::Action,
        menu::EditMenu,
    },
    ui::hint,
};
use crowbar_markup::{Arrow, Redaction, Spotlight};
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

pub(super) fn tool_icon(tool: Tool, editor: &Editor) -> Icon {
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
        Tool::Cut if editor.insert => Icon::Plus,
        Tool::Cut => Icon::Cut,
        Tool::Sample => Icon::Sample,
    }
}

fn tool_name(editor: &Editor, short: bool) -> &'static str {
    let name = |full, compact| if short { compact } else { full };
    match editor.tool {
        Tool::Arrow => match editor.arrow {
            Arrow::Standard => "Arrow",
            Arrow::Pointed => name("Pointed arrow", "Pointed"),
            Arrow::Curved => name("Curved arrow", "Curved"),
            Arrow::Double => name("Double arrow", "Double"),
        },
        Tool::Ellipse if editor.filled => name("Filled oval", "Solid oval"),
        Tool::Rectangle if editor.filled => name("Filled box", "Solid box"),
        Tool::Rectangle if short => "Box",
        Tool::Text if editor.pill => "Text pill",
        Tool::Cut if editor.insert => name("Insert strip", "Insert"),
        Tool::Cut => "Cut strip",
        Tool::Redact if editor.redaction == Redaction::Mosaic => name("Redact · Mosaic", "Mosaic"),
        Tool::Redact if editor.redaction == Redaction::Blur => name("Redact · Blur", "Blur"),
        Tool::Spotlight => match editor.spotlight {
            Spotlight::Ellipse => name("Spotlight · Oval", "Spot oval"),
            Spotlight::Rectangle => name("Spotlight · Box", "Spot box"),
            Spotlight::Rounded => name("Spotlight · Round", "Rounded"),
        },
        t => t.details().0,
    }
}

pub(super) fn size_label(editor: &Editor) -> String {
    if editor.selected.is_some() && !ToolStyle::current(editor).is_some_and(ToolStyle::has_width) {
        return "Size".into();
    }
    let width = (stroke_width(editor) * 10.).round() / 10.;
    format!("{width} px")
}

impl Output {
    pub(super) fn label(self, pinned: bool) -> &'static str {
        match self {
            Self::Ask => "Ask Agent",
            Self::Copy => "Copy",
            Self::Save => "Save",
            Self::Both => "Copy and save",
            Self::Draft => "Keep draft",
            Self::Pin if pinned => "Update pin",
            Self::Pin => "Pin",
        }
    }
}

impl EditorLayout {
    fn bar(self, p: Palette) -> Div {
        panel(p)
            .max_w_full()
            .p(px(self.padding))
            .gap(px(self.gap))
            .text_size(p.interface.px(if self.single { 12. } else { 13. }))
            .rounded(px(if self.single { 9. } else { 11. }))
            .on_scroll(|_, _, cx| cx.stop_propagation())
    }

    fn control(self, id: &'static str, name: &'static str, p: Palette, primary: bool) -> Stateful<Div> {
        button(id, name, p, primary)
            .h(px(self.row))
            .gap(px(4.))
            .whitespace_nowrap()
            .px(px(if self.single { 3. } else { 7. }))
    }
}

pub(super) fn swatch(color: u32, editor: &Editor, p: Palette) -> Stateful<Div> {
    let current = editor.current_color() == color;
    let (index, name) = COLORS
        .iter()
        .position(|&value| color == value)
        .map_or((COLORS.len(), "Sampled color".to_owned()), |index| {
            (index, format!("Color {}", index + 1))
        });
    let ink = if crowbar_theme::contrast_ratio(color, 0) > 4.5 {
        0
    } else {
        0xffffff
    };
    button(("ink", index), name, p, false)
        .aria_toggled(current.into())
        .aria_description(format!("#{color:06X}"))
        .when(index < COLORS.len(), |el| el.aria_keyshortcuts((index + 1).to_string()))
        .child(
            crowbar_ui::compact::color_sample(p.ui, color)
                .size(px(18.))
                .rounded_full()
                .flex()
                .items_center()
                .justify_center()
                .when(current, |el| el.child(p.icon(Icon::Check, ink, 13.))),
        )
}

fn style_button(
    editor: &Editor,
    layout: EditorLayout,
    p: Palette,
    small: bool,
    cx: &mut Context<Overlay>,
) -> Stateful<Div> {
    let color = editor.current_color();
    let size = size_label(editor);
    let btn = layout
        .control("style", "Color and size", p, false)
        .aria_keyshortcuts("P")
        .aria_description(format!("#{color:06X} · {size}"))
        .bg(rgb(p.surface))
        .child(
            div()
                .size(px(15.))
                .rounded_full()
                .border_1()
                .border_color(rgb(p.line))
                .bg(rgb(color)),
        )
        .when(small, |b| b.w(px(layout.icon)).px_0())
        .when(!small, |b| b.child(size).child(p.icon(Icon::ChevronDown, p.muted, 11.)))
        .on_click(cx.listener(|s, event, w, cx| {
            if fresh(event) {
                s.edit_menu(EditMenu::Style, w, cx);
            }
        }));
    hint(btn, "Color and size · P".into(), p)
}

fn tool_button(
    editor: &Editor,
    layout: EditorLayout,
    size: Pt,
    p: Palette,
    cx: &mut Context<Overlay>,
) -> Stateful<Div> {
    let narrow = size.x < f32::from(p.grow(320.));
    let short = size.x < f32::from(p.grow(465.));
    let name = tool_name(editor, short);
    let tools = layout
        .control("tool-menu", "Drawing tools", p, false)
        .aria_keyshortcuts("M")
        .aria_description(tool_name(editor, false))
        .bg(rgb(p.surface))
        .w(p.grow(if narrow {
            71.
        } else if short {
            101.
        } else {
            158.
        }))
        .px(px(2.))
        .when(cramped(size, p), |b| b.flex_shrink_1().min_w_0())
        .gap(px(if narrow { 2. } else { 5. }))
        .when(!narrow, |b| {
            b.child(p.icon(tool_icon(editor.tool, editor), p.text, 15.).flex_none())
        })
        .child(
            div()
                .debug_selector(|| "Active tool name".into())
                .when_else(cramped(size, p), |d| d.min_w_0().truncate(), Styled::flex_none)
                .child(name),
        )
        .child(p.icon(Icon::ChevronDown, p.muted, 11.).flex_none())
        .on_click(cx.listener(|s, event, w, cx| {
            if fresh(event) {
                s.edit_menu(EditMenu::Tools, w, cx);
            }
        }));
    hint(tools, format!("{} · Tools (M)", tool_name(editor, false)), p)
}

fn edit_strip(editor: &Editor, layout: EditorLayout, size: Pt, p: Palette, cx: &mut Context<Overlay>) -> Stateful<Div> {
    let narrow = size.x < f32::from(p.grow(320.));
    let crop = editor.picture().crop;
    let fit = layout
        .control("fit", "Fit to screen", p, false)
        .aria_keyshortcuts("0")
        .aria_description(format!("{} × {} px", crop.width, crop.height))
        .when(layout.inline, |b| b.px(px(4.)))
        .child(if size.x >= f32::from(p.grow(550.)) {
            format!("Fit  {} × {}", crop.width, crop.height)
        } else {
            "Fit".to_owned()
        })
        .on_click(cx.listener(|s, event, w, cx| {
            if fresh(event) {
                s.action(Action::Fit, w, cx);
            }
        }));
    let help = help_button(p).on_click(cx.listener(|s, event, _, cx| {
        if fresh(event) {
            s.shortcuts(cx);
        }
    }));
    let row = div().flex().items_center().max_w_full().gap(px(layout.gap));
    let row = if layout.inline {
        layout.tools(row, editor, p, cx)
    } else {
        row.child(tool_button(editor, layout, size, p, cx))
            .child(style_button(editor, layout, p, narrow, cx))
    };
    let row = row
        .children(
            [
                (Icon::Undo, "Undo", "Ctrl+Z", editor.document.can_undo(), Action::Undo),
                (
                    Icon::Redo,
                    "Redo",
                    "Ctrl+Shift+Z",
                    editor.document.can_redo(),
                    Action::Redo,
                ),
            ]
            .into_iter()
            .map(|(id, label, key, enabled, action)| {
                let btn = layout
                    .control(id.name(), label, p, false)
                    .w(px(layout.icon))
                    .px_0()
                    .aria_disabled(!enabled)
                    .aria_keyshortcuts(key)
                    .child(p.icon(id, p.text, 16.))
                    .when(!enabled, |b| b.opacity(0.4))
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                            if !event.is_keyboard() {
                                s.action(action, w, cx);
                            }
                        }))
                    });
                hint(btn, format!("{label} · {key}"), p)
            }),
        )
        .when(!layout.single, |bar| {
            bar.child(hint(fit, "Fit to screen · 0".into(), p)).child(hint(
                help.w(px(layout.icon)).h(px(layout.row)).px_0(),
                "Shortcuts · ?".into(),
                p,
            ))
        })
        .when(layout.single, |bar| {
            bar.child(
                layout
                    .control("finish-menu", "Finish", p, true)
                    .aria_keyshortcuts("O")
                    .aria_description("Ask Agent, pin or update a pin, copy, save or discard")
                    .w(p.grow(if narrow { 47. } else { 64. }))
                    .child("Finish")
                    .when(!narrow, |b| b.child(p.icon(Icon::ChevronDown, p.on_accent, 11.)))
                    .on_click(cx.listener(|s, event, w, cx| {
                        if fresh(event) {
                            s.edit_menu(EditMenu::Finish, w, cx);
                        }
                    })),
            )
        });
    layout
        .bar(p)
        .id("edit-tools")
        .role(Role::Group)
        .aria_label("Screenshot tools")
        .flex_col()
        .child(row)
        .when(layout.inline, |bar| bar.children(layout.styles(editor, p, cx)))
}

fn outputs(layout: EditorLayout, compact: bool, pinned: bool, p: Palette, cx: &mut Context<Overlay>) -> Div {
    let primary = if pinned { Output::Pin } else { Output::Both };
    layout
        .bar(p)
        .when(compact, |el| el.text_size(p.interface.px(12.)).gap(px(2.)))
        .child(
            layout
                .control("discard", "Cancel", p, false)
                .when(compact, |el| el.px(px(3.)))
                .child("Cancel")
                .on_click(cx.listener(|s, event, w, cx| {
                    if fresh(event) {
                        s.discard(w, cx);
                    }
                })),
        )
        .children(
            [Output::Ask, Output::Pin, Output::Copy, Output::Save, Output::Both].map(|output| {
                let label = output.label(pinned);
                let title = match output {
                    Output::Ask if compact => "Ask",
                    Output::Pin if pinned && compact => "Update",
                    _ => label,
                };
                layout
                    .control(label, label, p, output == primary)
                    .when(compact, |el| el.px(px(3.)))
                    .when(output == Output::Ask, |el| el.aria_keyshortcuts("Control+Shift+A"))
                    .when(output == Output::Pin, |el| el.aria_keyshortcuts("Control+P"))
                    .child(title)
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        if fresh(event) {
                            s.action(Action::Export(output), w, cx);
                        }
                    }))
            }),
        )
}

impl Overlay {
    pub(super) fn editor_controls(
        &self,
        el: Div,
        editor: &Editor,
        size: Pt,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Div {
        let layout = EditorLayout::new(size, p.text_size());
        let bottom = strip(false).bottom(px(layout.inset));
        if editor.dragging() {
            let readout = editor
                .crop_box()
                .map(|crop| ("Crop size", format!("{} × {} px", crop.width(), crop.height())))
                .or_else(|| {
                    editor.band().map(|band| {
                        let action = if band.insert { "Insert" } else { "Cut" };
                        ("Strip size", format!("{action} · {} px", band.span().1))
                    })
                });
            return el.when_some(readout, |el, (label, text)| {
                el.child(
                    bottom.child(
                        card(p)
                            .debug_selector(|| label.to_owned())
                            .h(p.grow(28.))
                            .px(px(10.))
                            .py_0()
                            .rounded(px(7.))
                            .font(p.mono.font())
                            .text_size(p.mono.px(12.))
                            .child(text),
                    ),
                )
            });
        }
        if let Some(label) = &editor.label {
            let at = editor.viewport(canvas(size, p.text_size())).screen(label.point);
            let width = 360f32.min(size.x - 16.).max(1.);
            let min_top = if layout.inline { layout.strip_height() + 8. } else { 8. };
            let field = f32::from(p.grow(38.)) + 10.;
            let top =
                at.y.clamp(min_top, (size.y - layout.strip_height() - field).max(min_top));
            let left = at.x.clamp(8., (size.x - width - 8.).max(8.));
            let bar = layout
                .bar(p)
                .when(!layout.inline, |bar| {
                    bar.child(style_button(editor, layout, p, size.x < f32::from(p.grow(300.)), cx))
                })
                .child(
                    layout
                        .control("cancel-label", "Cancel label", p, false)
                        .child("Cancel")
                        .on_click(cx.listener(|s, event, w, cx| {
                            if fresh(event) {
                                s.cancel_text(w, cx);
                            }
                        })),
                )
                .child(
                    layout
                        .control("finish-label", "Finish label", p, true)
                        .child("Done")
                        .on_click(cx.listener(|s, event, w, cx| {
                            if fresh(event) {
                                s.finish_text(w, cx);
                            }
                        })),
                );
            return el
                .when(layout.inline, |el| {
                    el.child(
                        strip(true)
                            .top(px(layout.inset))
                            .child(layout.bar(p).children(layout.styles(editor, p, cx))),
                    )
                })
                .child(
                    div()
                        .id("label-field")
                        .absolute()
                        .left(px(left))
                        .top(px(top))
                        .w(px(width))
                        .debug_selector(|| "Label field".to_owned())
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .child(label.input.field.clone()),
                )
                .child(bottom.child(bar));
        }
        let tools = edit_strip(editor, layout, size, p, cx);
        if layout.single {
            el.child(bottom.child(tools))
        } else {
            el.child(strip(true).top(px(layout.inset)).child(tools))
                .child(bottom.child(outputs(
                    layout,
                    size.x < f32::from(p.grow(465.)),
                    self.pin.is_some(),
                    p,
                    cx,
                )))
        }
    }
}
