// SPDX-License-Identifier: MIT

use super::{
    Page, Settings, Tools, edit,
    fonts::Picker,
    parts::{Group, Item, Measures, row, section},
};
use crowbar_theme::typography::TextSize;
use crowbar_ui::{FontRole, TEXT_TECHNICAL};
use gpui::{Context, Div, div, prelude::*, px};
use std::rc::Rc;

pub(super) fn sizes(cx: &mut Context<Settings>) -> Group {
    Group::new("Text size", TextSize::STOPS.len(), cx)
}

pub(super) fn render(group: &Group, pickers: &[Picker; 2], page: &Page<'_>, m: Measures, tools: &Tools<'_, '_>) -> Div {
    let p = tools.palette;
    let current = page.state.preferences().text_size;
    let largest = f32::from(TextSize::STOPS[TextSize::STOPS.len() - 1].px());
    let sizes = TextSize::STOPS
        .map(|size| {
            let face = div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(1.))
                .child(
                    div()
                        .h(px(largest * 1.3))
                        .flex()
                        .items_end()
                        .text_size(px(size.px().into()))
                        .line_height(px(f32::from(size.px()) * 1.3))
                        .child("A"),
                )
                .child(
                    div()
                        .text_size(p.interface.px(TEXT_TECHNICAL))
                        .child(size.px().to_string()),
                );
            Item::new(size.to_string(), size == current, face)
        })
        .into();
    let height = largest * 1.3 + f32::from(p.grow(24.));
    let choose = Rc::new(|this: &mut Settings, at: usize, cx: &mut Context<Settings>| {
        edit(this, cx, |preferences| preferences.text_size = TextSize::STOPS[at]);
    });
    section("Text", p)
        .child(row(
            "Size",
            group.strip(sizes, height, page.editable, choose, tools),
            m,
            p,
        ))
        .children(
            [
                (FontRole::Interface, "Interface font"),
                (FontRole::Monospace, "Monospace font"),
            ]
            .map(|(role, label)| {
                let picker = &pickers[super::packs::Shelf::role(role)];
                row(label, picker.render(page, m, tools), m, p)
            }),
        )
}
