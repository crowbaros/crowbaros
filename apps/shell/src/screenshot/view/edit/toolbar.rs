// SPDX-License-Identifier: MIT

use super::{Action, Editor, EditorLayout, Icon, Overlay, Palette, Redaction, Tool, fresh, hint, swatch, tool_icon};
use crate::screenshot::editor::{COLORS, ToolStyle, stroke_width};
use gpui::{prelude::*, *};

const GROUPS: &[&[Tool]] = &[
    &[Tool::Select],
    &[
        Tool::Arrow,
        Tool::Line,
        Tool::Pen,
        Tool::Highlighter,
        Tool::Text,
        Tool::Number,
    ],
    &[Tool::Rectangle, Tool::Ellipse],
    &[Tool::Spotlight, Tool::Redact],
    &[Tool::Crop, Tool::Cut],
    &[Tool::Sample],
];

impl EditorLayout {
    fn divider(self, p: Palette) -> Div {
        div()
            .flex_none()
            .mx(px(self.gap))
            .w(px(1.))
            .h(px(self.icon - 8.))
            .bg(rgb(p.line))
    }

    fn choice(
        self,
        label: &'static str,
        active: bool,
        p: Palette,
        action: Action,
        cx: &mut Context<Overlay>,
    ) -> Stateful<Div> {
        self.control(label, label, p, false)
            .aria_toggled(active.into())
            .border_1()
            .border_color(transparent_black())
            .when(active, |b| b.bg(rgb(p.surface)).border_color(rgb(p.accent)))
            .on_click(cx.listener(move |s, event, w, cx| {
                if fresh(event) && !(active && matches!(action, Action::Variant(_))) {
                    s.action(action, w, cx);
                }
            }))
    }

    pub(super) fn tools(self, mut row: Div, editor: &Editor, p: Palette, cx: &mut Context<Overlay>) -> Div {
        for group in GROUPS {
            row = row
                .children(group.iter().map(|&tool| {
                    let (name, key) = tool.details();
                    let active = tool == editor.tool;
                    let button = self
                        .choice(name, active, p, Action::Choose(tool), cx)
                        .aria_keyshortcuts(key)
                        .w(px(self.icon))
                        .px_0()
                        .child(p.icon(tool_icon(tool, editor), if active { p.accent } else { p.text }, 16.));
                    hint(button, format!("{name} · {}", key.to_uppercase()), p)
                }))
                .child(self.divider(p));
        }
        row
    }

    pub(super) fn styles(self, editor: &Editor, p: Palette, cx: &mut Context<Overlay>) -> Option<Stateful<Div>> {
        let style = ToolStyle::current(editor)?;
        let options = style.choices();
        let compact = self.icon < 28.;
        let mut row = div()
            .id("edit-style")
            .role(Role::Group)
            .aria_label("Tool options")
            .flex()
            .items_center()
            .gap(px(self.gap))
            .text_size(p.interface.px(if compact { 12. } else { 13. }))
            .children(options.iter().map(|&(name, option)| {
                let label = if option == ToolStyle::Insert(false) {
                    "Cut strip"
                } else {
                    name
                };
                let chip = self
                    .choice(label, option == style, p, Action::Variant(option), cx)
                    .px(px(if compact { 4. } else { 7. }))
                    .child(name);
                if option == ToolStyle::Redact(Redaction::Blur) {
                    hint(chip, "Cover with a soft, opaque pattern".into(), p)
                } else {
                    chip
                }
            }));
        if style.has_ink() {
            row = row
                .when(!options.is_empty(), |row| row.child(self.divider(p)))
                .children(COLORS.into_iter().chain(editor.custom_color()).map(|color| {
                    let button = swatch(color, editor, p)
                        .w(px(self.icon))
                        .h(px(self.row))
                        .px_0()
                        .on_click(cx.listener(move |s, event, w, cx| {
                            if fresh(event) {
                                s.action(Action::Color(color), w, cx);
                            }
                        }));
                    hint(button, format!("#{color:06X}"), p)
                }));
        }
        if style.has_width() {
            let width = stroke_width(editor);
            let size = super::size_label(editor);
            let step = |up: bool| {
                let (label, icon, enabled) = if up {
                    ("Increase size", Icon::Plus, width < 48.)
                } else {
                    ("Decrease size", Icon::Minus, width > 1.)
                };
                let button = self
                    .control(label, label, p, false)
                    .w(px(self.icon))
                    .px_0()
                    .aria_disabled(!enabled)
                    .child(p.icon(icon, p.text, 15.))
                    .when(!enabled, |b| b.opacity(0.4))
                    .when(enabled, |b| {
                        b.on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                            if !event.is_keyboard() {
                                s.action(Action::Size(up), w, cx);
                            }
                        }))
                    });
                hint(button, label.into(), p)
            };
            row = row
                .child(self.divider(p))
                .child(step(false))
                .child(
                    div()
                        .id("stroke-width")
                        .role(Role::Status)
                        .aria_label(format!("Size {size}"))
                        .min_w(p.grow(46.))
                        .whitespace_nowrap()
                        .text_center()
                        .font(p.mono.font())
                        .text_size(p.mono.px(12.))
                        .child(size),
                )
                .child(step(true));
        }
        Some(row)
    }
}
