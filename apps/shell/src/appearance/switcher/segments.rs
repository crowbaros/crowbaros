// SPDX-License-Identifier: MIT

use crowbar_ui::UiPalette;
use gpui::{prelude::*, *};

pub(super) fn track(p: UiPalette) -> Div {
    div()
        .flex()
        .items_center()
        .p(px(2.))
        .gap(px(2.))
        .rounded(px(8.))
        .bg(rgba((p.text << 8) | 0x11))
}

pub(super) fn segment(el: Stateful<Div>, selected: bool, p: UiPalette) -> Stateful<Div> {
    el.rounded(px(6.))
        .line_height(p.interface.line(20.))
        .text_color(rgb(if selected { p.text } else { p.muted }))
        .when(selected, |el| el.bg(rgb(p.canvas)).border_1().border_color(rgb(p.line)))
}
