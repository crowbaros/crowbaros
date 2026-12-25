// SPDX-License-Identifier: MIT

use super::{AppearanceState, Rows, Tools};
use gpui::{Div, FocusHandle, div, prelude::*};

pub(super) struct Editor<'a, 'b> {
    pub(super) state: &'a AppearanceState,
    pub(super) tools: &'a Tools<'a, 'b>,
    pub(super) rows: Rows<'a>,
    pub(super) reader: &'a FocusHandle,
    pub(super) editable: bool,
}

impl Editor<'_, '_> {
    pub(super) fn heading(&self, title: &'static str) -> Div {
        let p = self.tools.palette;
        div()
            .pl_2()
            .text_size(p.interface.px(15.))
            .font_weight(p.interface.emphasis())
            .child(title)
    }
}
