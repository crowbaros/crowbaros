// SPDX-License-Identifier: MIT

use super::{AppearancePage, AppearanceState, state::Unreadable, tools::Tools};
use crate::{
    Settings,
    pages::common::{PageAction, page_action_button, tab_focus},
};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};

pub(super) struct Controls {
    reset: FocusHandle,
    retry: FocusHandle,
}

impl Controls {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            reset: tab_focus(cx),
            retry: tab_focus(cx),
        }
    }

    pub(super) fn leave(&self, shown: bool, next: &FocusHandle, window: &mut Window, cx: &mut Context<Settings>) {
        if !shown && (self.reset.is_focused(window) || self.retry.is_focused(window)) {
            window.focus(next, cx);
        }
    }

    pub(super) fn render(&self, problem: &Unreadable, state: &AppearanceState, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let title = "Your saved appearance cannot be read";
        let advice = if problem.resets {
            "Reset it to choose themes again. The desktop returns to Nullkeel Dark, and the unreadable file is kept."
        } else {
            "Nothing was changed. Try again once the file can be read."
        };
        let action = |id: &'static str, focus, label: &'static str, primary, enabled| PageAction {
            id: id.into(),
            focus,
            label: label.into(),
            p,
            primary,
            enabled,
        };
        let idle = state.ready() && !state.sending();
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .max_w(p.grow(560.))
            .py_2()
            .child(
                div()
                    .id("appearance-unreadable")
                    .role(Role::Heading)
                    .aria_label(title)
                    .text_size(p.interface.px(18.))
                    .line_height(p.interface.line(24.))
                    .font_weight(gpui::FontWeight::BOLD)
                    .child(title),
            )
            .child(
                div()
                    .id("appearance-problem")
                    .role(Role::Alert)
                    .aria_label(format!("{} {advice}", problem.message))
                    .flex()
                    .flex_col()
                    .gap_2()
                    .line_height(p.interface.line(19.))
                    .text_size(p.interface.px(13.))
                    .child(problem.message.clone())
                    .child(div().text_color(rgb(p.muted)).child(advice)),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .pt_1()
                    .when(problem.resets, |row| {
                        row.child(page_action_button(
                            action("reset-appearance", &self.reset, "Reset appearance", true, idle),
                            window,
                            cx,
                            |this, _, cx| this.pages.appearance.reset(cx),
                        ))
                    })
                    .child(page_action_button(
                        action("read-appearance", &self.retry, "Try again", !problem.resets, idle),
                        window,
                        cx,
                        |this, window, cx| this.reload(&crate::Reload, window, cx),
                    )),
            )
    }
}

impl AppearancePage {
    fn reset(&mut self, cx: &mut Context<Settings>) {
        if let Some(step) = self.state.reset() {
            self.write(step, cx);
            cx.notify();
        }
    }
}
