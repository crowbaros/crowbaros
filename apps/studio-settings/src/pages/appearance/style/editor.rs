// SPDX-License-Identifier: MIT

use super::{AppearanceState, Rows, Tools};
use crowbar_ui::{ButtonLabel, Icon};
use gpui::{Div, FocusHandle, div, prelude::*};

pub(super) struct Editor<'a, 'b> {
    pub(super) state: &'a AppearanceState,
    pub(super) tools: &'a Tools<'a, 'b>,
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
                    this.pages.appearance.step_out(w, cx);
                    this.navigation.reveal = true;
                },
            ))
    }
}
