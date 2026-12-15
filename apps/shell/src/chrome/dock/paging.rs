// SPDX-License-Identifier: MIT

use super::{Dock, DockFit};
use crate::{theme::Palette, ui::icon};
use gpui::{prelude::*, *};

#[derive(Default)]
pub(super) struct Paging {
    pub(super) pressed: Option<DockFit>,
    pub(super) restored: bool,
    wheel: f32,
}

impl Dock {
    pub(super) fn click(
        &self,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &ClickEvent, &mut Context<Self>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, event: &ClickEvent, _, cx| {
            let pressed = this.paging.pressed.take().is_some();
            if event.click_count() == 1 {
                this.paging.restored = false;
            }
            if event.is_keyboard() || (pressed && !this.paging.restored) {
                action(this, event, cx);
            }
        })
    }

    pub(super) fn scroll(&mut self, event: &ScrollEvent, fit: DockFit, cx: &mut Context<Self>) {
        if event.modifiers.modified() {
            self.paging.wheel = 0.;
            return;
        }
        let stride = px(fit.stride());
        let delta = event.delta.pixel_delta(stride);
        let amount = -if delta.x.abs() > delta.y.abs() {
            delta.x
        } else {
            delta.y
        } / stride;
        if self.paging.wheel.signum() != amount.signum() {
            self.paging.wheel = 0.;
        }
        self.paging.wheel += amount;
        let steps = self.paging.wheel.trunc() as isize;
        self.paging.wheel = self.paging.wheel.fract();
        let first = self.model.read(cx).dock_first;
        let next = first.saturating_add_signed(steps).min(fit.last());
        if next != first {
            self.page(next, cx);
        }
        cx.stop_propagation();
    }

    pub(super) fn arrow(&self, forward: bool, fit: DockFit, p: Palette, cx: &Context<Self>) -> Stateful<Div> {
        let (name, text, next) = if forward {
            (
                "chevron-right",
                "Next dock items",
                ((fit.first / fit.visible + 1) * fit.visible).min(fit.last()),
            )
        } else {
            (
                "chevron-left",
                "Previous dock items",
                fit.first.saturating_sub(1) / fit.visible * fit.visible,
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
                    .on_click(self.click(cx, move |this, _, cx| {
                        this.paging.wheel = 0.;
                        this.page(next, cx);
                    }))
            })
    }

    fn page(&mut self, first: usize, cx: &mut Context<Self>) {
        self.hovered = None;
        self.paging.pressed = None;
        self.model.update(cx, |m, _| m.dock_first = first);
        cx.notify();
    }
}
