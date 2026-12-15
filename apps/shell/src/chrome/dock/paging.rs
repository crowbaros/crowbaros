// SPDX-License-Identifier: MIT

use super::{Dock, DockFit};
use crate::{theme::Palette, ui::icon};
use gpui::{prelude::*, *};

impl Dock {
    pub(super) fn arrow(&self, forward: bool, fit: DockFit, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let (name, text, next) = if forward {
            (
                "chevron-right",
                "Next dock items",
                (fit.first + fit.visible).min(fit.last),
            )
        } else {
            (
                "chevron-left",
                "Previous dock items",
                fit.first.saturating_sub(fit.visible),
            )
        };
        let enabled = next != fit.first;
        div()
            .id(name)
            .role(Role::Button)
            .aria_label(text)
            .aria_disabled(!enabled)
            .w(px(fit.slot))
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .child(icon(name, p.text, 14.))
            .when(!enabled, |d| d.opacity(0.35))
            .when(enabled, |d| {
                d.cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if this.model.read(cx).dock_first == fit.first {
                            this.page(next, cx);
                        }
                    }))
            })
    }

    fn page(&mut self, first: usize, cx: &mut Context<Self>) {
        self.hovered = None;
        self.model.update(cx, |m, _| m.dock_first = first);
        cx.notify();
    }
}
