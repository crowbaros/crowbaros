// SPDX-License-Identifier: MIT

use super::{
    Overlay, Palette, Pt, button, card,
    controls::{fresh, help_button},
    hint, icon, panel, rect, strip,
};
use crate::screenshot::{
    Output,
    document::{Arrow, Spotlight},
    editor::{Editor, EditorLayout, Tool},
    input::Action,
    menu::EditMenu,
};
use gpui::{prelude::*, *};

impl Tool {
    pub(super) fn icon(self, editor: &Editor) -> &'static str {
        match self {
            Self::Select => "pointer",
            Self::Arrow => "arrow",
            Self::Line => "line",
            Self::Pen => "pencil",
            Self::Highlighter => "highlight",
            Self::Number => "number",
            Self::Rectangle => "rectangle",
            Self::Ellipse => "ellipse",
            Self::Spotlight => "spotlight",
            Self::Redact => "redact",
            Self::Text => "text",
            Self::Crop => "crop",
            Self::Cut if editor.insert => "plus",
            Self::Cut => "cut",
            Self::Sample => "sample",
        }
    }
}

impl Editor {
    fn tool_name(&self, short: bool) -> &'static str {
        match self.tool {
            Tool::Arrow => match self.arrow {
                Arrow::Standard => "Arrow",
                Arrow::Pointed => {
                    if short {
                        "Pointed"
                    } else {
                        "Pointed arrow"
                    }
                }
                Arrow::Curved => {
                    if short {
                        "Curved"
                    } else {
                        "Curved arrow"
                    }
                }
                Arrow::Double => {
                    if short {
                        "Double"
                    } else {
                        "Double arrow"
                    }
                }
            },
            Tool::Ellipse if self.filled => "Filled oval",
            Tool::Rectangle if self.filled => "Filled box",
            Tool::Text if self.pill => "Text pill",
            Tool::Cut if self.insert => "Insert strip",
            Tool::Cut => "Cut strip",
            Tool::Redact if self.mosaic => {
                if short {
                    "Mosaic"
                } else {
                    "Redact · Mosaic"
                }
            }
            Tool::Spotlight => match self.spotlight {
                Spotlight::Ellipse => {
                    if short {
                        "Spot oval"
                    } else {
                        "Spotlight · Oval"
                    }
                }
                Spotlight::Rectangle => {
                    if short {
                        "Spot box"
                    } else {
                        "Spotlight · Box"
                    }
                }
                Spotlight::Rounded => {
                    if short {
                        "Rounded"
                    } else {
                        "Spotlight · Round"
                    }
                }
            },
            t => t.details().0,
        }
    }

    pub(super) fn size_label(&self) -> String {
        if self.selected.is_some() {
            return "Size".into();
        }
        let width = self.label.as_ref().map_or(self.width, |label| label.width);
        format!("{width:.1} px")
    }
}

impl Output {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Copy => "Copy",
            Self::Save => "Save",
            Self::Both => "Copy and save",
            Self::Draft => "Keep draft",
        }
    }
}

impl EditorLayout {
    fn bar(self, p: Palette) -> Div {
        panel(p)
            .p(px(self.padding))
            .gap(px(if self.single { 2. } else { 4. }))
            .text_size(px(if self.single { 12. } else { 13. }))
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

fn style_button(
    editor: &Editor,
    layout: EditorLayout,
    p: Palette,
    small: bool,
    cx: &mut Context<Overlay>,
) -> Stateful<Div> {
    let color = editor.current_color();
    let size = editor.size_label();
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
        .when(small, |b| b.w(px(layout.row)).px_0())
        .when(!small, |b| b.child(size).child(icon("chevron-down", p.muted, 11.)))
        .on_click(cx.listener(|s, event, w, cx| {
            if fresh(event) {
                s.edit_menu(EditMenu::Style, w, cx);
            }
        }));
    hint(btn, "Color and size · P".into(), p)
}

fn edit_strip(editor: &Editor, layout: EditorLayout, size: Pt, p: Palette, cx: &mut Context<Overlay>) -> Stateful<Div> {
    let narrow = size.x < 320.;
    let short = size.x < 465.;
    let name = editor.tool_name(short);
    let tools = layout
        .control("tool-menu", "Drawing tools", p, false)
        .aria_keyshortcuts("M")
        .aria_description(editor.tool_name(false))
        .bg(rgb(p.surface))
        .w(px(if narrow {
            71.
        } else if short {
            101.
        } else {
            158.
        }))
        .px(px(2.))
        .gap(px(if narrow { 2. } else { 5. }))
        .when(!narrow, |b| b.child(icon(editor.tool.icon(editor), p.text, 15.)))
        .child(
            div()
                .debug_selector(|| "Active tool name".into())
                .flex_none()
                .child(name),
        )
        .child(icon("chevron-down", p.muted, 11.))
        .on_click(cx.listener(|s, event, w, cx| {
            if fresh(event) {
                s.edit_menu(EditMenu::Tools, w, cx);
            }
        }));
    let crop = editor.picture().crop;
    let fit = layout
        .control("fit", "Fit to screen", p, false)
        .aria_keyshortcuts("0")
        .child(if size.x >= 550. {
            format!("Fit  {} × {}", crop.width, crop.height)
        } else {
            "Fit".to_owned()
        })
        .on_click(cx.listener(|s, event, w, cx| {
            if fresh(event) {
                s.action(Action::Fit, w, cx);
            }
        }));
    layout
        .bar(p)
        .id("edit-tools")
        .role(Role::Group)
        .aria_label("Screenshot tools")
        .child(hint(tools, "Drawing tools · M".into(), p))
        .child(style_button(editor, layout, p, narrow, cx))
        .children(
            [
                ("undo", "Undo", "Ctrl+Z", editor.document.can_undo(), Action::Undo),
                ("redo", "Redo", "Ctrl+Shift+Z", editor.document.can_redo(), Action::Redo),
            ]
            .into_iter()
            .map(|(id, label, key, enabled, action)| {
                let btn = layout
                    .control(id, label, p, false)
                    .w(px(layout.row))
                    .px_0()
                    .aria_disabled(!enabled)
                    .aria_keyshortcuts(key)
                    .child(icon(id, p.text, 16.))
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
                help_button(p, cx).size(px(layout.row)).px_0(),
                "Shortcuts".into(),
                p,
            ))
        })
        .when(layout.single, |bar| {
            bar.child(
                layout
                    .control("finish-menu", "Finish", p, true)
                    .aria_keyshortcuts("O")
                    .aria_description("Copy, save or discard")
                    .w(px(if narrow { 47. } else { 64. }))
                    .child("Finish")
                    .when(!narrow, |b| b.child(icon("chevron-down", p.on_accent, 11.)))
                    .on_click(cx.listener(|s, event, w, cx| {
                        if fresh(event) {
                            s.edit_menu(EditMenu::Finish, w, cx);
                        }
                    })),
            )
        })
}

fn outputs(layout: EditorLayout, p: Palette, cx: &mut Context<Overlay>) -> Div {
    layout
        .bar(p)
        .child(
            layout
                .control("discard", "Cancel", p, false)
                .child("Cancel")
                .on_click(cx.listener(|s, event, w, cx| {
                    if fresh(event) {
                        s.discard(w, cx);
                    }
                })),
        )
        .children([Output::Copy, Output::Save, Output::Both].map(|output| {
            let label = output.label();
            layout
                .control(label, label, p, output == Output::Both)
                .child(label)
                .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                    if fresh(event) {
                        s.action(Action::Export(output), w, cx);
                    }
                }))
        }))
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
        let layout = EditorLayout::new(size);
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
                            .h(px(28.))
                            .px(px(10.))
                            .py_0()
                            .rounded(px(7.))
                            .font_family(crowbar_ui::FONT_MONO)
                            .text_size(px(12.))
                            .child(text),
                    ),
                )
            });
        }
        if let Some(label) = &editor.label {
            let at = editor.viewport(size).screen(label.point);
            let width = 360f32.min(size.x - 16.).max(1.);
            let top = at.y.clamp(8., (size.y - layout.strip_height() - 48.).max(8.));
            let left = at.x.clamp(8., (size.x - width - 8.).max(8.));
            let bar = layout
                .bar(p)
                .child(style_button(editor, layout, p, size.x < 300., cx))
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
                .child(
                    rect(left, top, width, 42.)
                        .id("label-field")
                        .debug_selector(|| "Label field".to_owned())
                        .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                        .child(label.input.clone()),
                )
                .child(bottom.child(bar));
        }
        let tools = edit_strip(editor, layout, size, p, cx);
        if layout.single {
            el.child(bottom.child(tools))
        } else {
            el.child(strip(true).top(px(layout.inset)).child(tools))
                .child(bottom.child(outputs(layout, p, cx)))
        }
    }
}
