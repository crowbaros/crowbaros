// SPDX-License-Identifier: MIT

use super::{AppearanceState, Settings, Tools};
use crate::pages::choices::Rows;
use crowbar_ui::{ButtonLabel, Icon};
use gpui::{Context, Div, FocusHandle, div, prelude::*};

pub(super) struct Editor<'a, 'b> {
    pub(super) state: &'a AppearanceState,
    pub(super) tools: Tools<'a, 'b>,
    pub(super) rows: Rows<'a>,
    pub(super) reader: &'a FocusHandle,
    pub(super) editable: bool,
    pub(super) back: &'a FocusHandle,
}

impl Editor<'_, '_> {
    pub(super) fn heading(&self, title: &'static str) -> Div {
        let p = self.tools.palette;
        div()
            .flex()
            .items_center()
            .flex_wrap()
            .justify_between()
            .gap_1()
            .child(
                div()
                    .pl_2()
                    .text_size(p.interface.px(15.))
                    .font_weight(p.interface.emphasis())
                    .child(title),
            )
            .child(self.tools.link(
                "show-details",
                self.back,
                ButtonLabel::leading(Icon::ChevronLeft, "Theme details"),
                true,
                |this, w, cx| {
                    this.pages.appearance.dismiss_details(w, cx);
                    this.navigation.reveal = true;
                },
            ))
    }
}

pub(super) fn edit(this: &mut Settings, cx: &mut Context<Settings>, apply: impl FnOnce(&mut AppearanceState)) {
    let state = &mut this.pages.appearance.state;
    if state.in_flight() || state.load_error || this.close_guard.confirming_close {
        return;
    }
    apply(state);
    state.mark_changed();
    state.log_preview();
    this.navigation.reveal = true;
    this.close_guard.keep_editing();
    cx.notify();
}
