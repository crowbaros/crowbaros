// SPDX-License-Identifier: MIT

use super::{
    Command, DockMenu, Menu, Target,
    layout::{HEADING, Layout},
};
use crate::theme::Palette;
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

impl DockMenu {
    fn arrow(&self, forward: bool, last: usize, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let (id, label, step) = if forward {
            (Icon::ChevronDown, "Next item", 1)
        } else {
            (Icon::ChevronUp, "Previous item", -1)
        };
        let enabled = if forward { self.first < last } else { self.first > 0 };
        div()
            .id(id.name())
            .role(Role::Button)
            .aria_label(label)
            .aria_disabled(!enabled)
            .size(px(HEADING))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .child(p.icon(id, p.text, 14.))
            .when(!enabled, |d| d.opacity(0.35))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .on_click(cx.listener(move |this, _, w, cx| {
                        cx.stop_propagation();
                        this.wheel_delta = 0.;
                        this.move_list(step, last, w, cx);
                    }))
            })
    }

    pub(super) fn heading(
        &self,
        menu: &Menu,
        layout: Layout,
        p: Palette,
        cx: &mut Context<Self>,
    ) -> Option<Stateful<Div>> {
        let title = if layout.compact {
            match self.target {
                Target::App(_) if matches!(menu.rows[0].primary, Command::Open) => return None,
                Target::App(_) => menu.title.as_deref().unwrap_or(&menu.rows[0].label),
                Target::Overflow => "Minimized",
                _ => menu.title.as_deref()?,
            }
        } else {
            menu.title.as_deref()?
        }
        .replace(['\r', '\n'], " ");
        let context = menu.context.as_deref();
        let mut label = context.map_or_else(|| title.clone(), |detail| format!("{title} · {detail}"));
        let paging = layout.compact && layout.last() > 0;
        let range = if layout.visible == 1 {
            format!("{}", self.first + 1)
        } else {
            format!("{}–{}", self.first + 1, self.first + layout.visible)
        };
        if paging {
            label = format!("{label} · {range} of {}", layout.split);
        }
        let header = div()
            .id("dock-menu-title")
            .role(Role::Heading)
            .aria_label(label)
            .flex()
            .items_center()
            .flex_none()
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.muted))
            .when(layout.compact, |d| {
                d.pl(px(6.)).pr(px(2.)).gap(px(3.)).h(p.grow(HEADING))
            })
            .when(!layout.compact, |d| d.px(px(9.)).py(px(4.)).gap(px(8.)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .font_weight(FontWeight::SEMIBOLD)
                    .truncate()
                    .child(title),
            );
        Some(if paging {
            header
                .child(
                    div()
                        .text_size(p.interface.px(11.5))
                        .flex_none()
                        .child(format!("{range}/{}", layout.split)),
                )
                .child(self.arrow(false, layout.last(), p, cx))
                .child(self.arrow(true, layout.last(), p, cx))
        } else {
            header.when_some(context, |d, detail| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(p.interface.px(11.5))
                        .child(detail.to_owned()),
                )
            })
        })
    }
}
