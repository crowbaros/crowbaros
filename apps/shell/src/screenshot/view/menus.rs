// SPDX-License-Identifier: MIT

use super::{Overlay, Palette, Pt, Screen, Sheet, button, hint, menu_item};
use crate::screenshot::{
    editor::{COLORS, Editor},
    menu::{Choice, EditMenu},
};
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

pub(super) fn show_names(size: Pt, p: Palette) -> bool {
    size.x >= f32::from(p.grow(498.)) && size.y >= f32::from(p.grow(250.))
}

impl EditMenu {
    pub(super) fn heading(self) -> (&'static str, &'static str, f32) {
        match self {
            Self::Tools => ("Drawing tools", "Close tools", 530.),
            Self::Style => ("Color and size", "Close style", 294.),
            Self::Finish => ("Finish", "Close finish menu", 272.),
        }
    }
}

fn swatch(color: u32, editor: &Editor, p: Palette) -> Stateful<Div> {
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
        .role(Role::MenuItemRadio)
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

impl Choice {
    fn tile(self, editor: &Editor, p: Palette, labels: bool) -> Stateful<Div> {
        match self {
            Self::Tool(tool) => {
                let (name, key) = tool.details();
                let current = tool == editor.tool;
                button(name, name, p, current)
                    .role(Role::MenuItemRadio)
                    .aria_toggled(current.into())
                    .aria_keyshortcuts(key)
                    .child(p.icon(
                        super::edit::tool_icon(tool, editor),
                        if current { p.on_accent } else { p.text },
                        if labels { 18. } else { 15. },
                    ))
                    .when(labels, |el| {
                        el.flex_col().gap(px(2.)).text_size(p.interface.px(11.5)).child(name)
                    })
            }
            Self::Color(color) => swatch(color, editor, p),
            Self::Size(up) => {
                let name = if up { "Increase size" } else { "Decrease size" };
                button(name, name, p, false)
                    .bg(rgb(p.surface))
                    .aria_keyshortcuts(if up { "+" } else { "-" })
                    .child(p.icon(if up { Icon::Plus } else { Icon::Minus }, p.text, 15.))
            }
            Self::Fit => button("fit", "Fit to screen", p, false)
                .aria_keyshortcuts("0")
                .child("Fit"),
            Self::Help => button("keys", "Shortcuts", p, false)
                .aria_keyshortcuts("?")
                .child("Shortcuts"),
            Self::Export(output) => button(output.label(), output.label(), p, false).child(output.label()),
            Self::Discard => button("discard", "Discard", p, false).child("Discard"),
        }
    }
}

impl Overlay {
    pub(super) fn menu_choices(
        &self,
        menu: EditMenu,
        cursor: Option<Choice>,
        size: Pt,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let list = div()
            .id("screenshot-editor-actions")
            .role(Role::Menu)
            .aria_label(menu.heading().0)
            .w_full()
            .flex()
            .flex_col()
            .gap(px(3.));
        let Screen::Edit(editor) = &self.screen else {
            return list;
        };
        let labels = show_names(size, p);
        let compact = size.y < f32::from(p.grow(260.)) || size.x < f32::from(p.grow(340.));
        let rows = menu.rows(editor);
        list.children(rows.into_iter().map(|row| {
            let mut line = div().flex().items_center().gap(px(3.)).w_full();
            for choice in row {
                if choice == Choice::Size(true) {
                    line = line.child(
                        div()
                            .w(p.grow(78.))
                            .text_center()
                            .child(super::edit::size_label(editor)),
                    );
                }
                let height = if labels && matches!(choice, Choice::Tool(_)) {
                    46.
                } else if compact {
                    24.
                } else {
                    32.
                };
                let filled = choice == Choice::Tool(editor.tool);
                let btn = choice
                    .tile(editor, p, labels)
                    .when(!matches!(choice, Choice::Tool(_) | Choice::Color(_)), |el| {
                        el.role(Role::MenuItem)
                    })
                    .flex_1()
                    .min_w_0()
                    .px_0()
                    .h(p.grow(height))
                    .whitespace_nowrap()
                    .when(compact, |el| el.text_size(p.interface.px(12.)))
                    .map(|tile| menu_item(tile, (cursor == Some(choice)).then_some(&self.focus), filled, p))
                    .on_click(cx.listener(move |s, event: &ClickEvent, w, cx| {
                        if !event.is_keyboard() && (event.click_count() == 1 || matches!(choice, Choice::Size(_))) {
                            s.use_choice(choice, w, cx);
                        }
                    }));
                line = line.child(if let Choice::Tool(tool) = choice {
                    if labels {
                        let (name, key) = tool.details();
                        hint(btn, format!("{name} · {}", key.to_uppercase()), p)
                    } else {
                        btn.on_hover(cx.listener(move |s, entered: &bool, _, cx| {
                            if let Some(Sheet::Edit {
                                menu: EditMenu::Tools,
                                hover,
                                ..
                            }) = &mut s.sheet
                                && (*entered || *hover == Some(tool))
                            {
                                *hover = entered.then_some(tool);
                                cx.notify();
                            }
                        }))
                    }
                } else {
                    btn
                });
            }
            line
        }))
    }
}
