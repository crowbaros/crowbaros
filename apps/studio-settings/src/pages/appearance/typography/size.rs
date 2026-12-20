// SPDX-License-Identifier: MIT

use super::{Settings, Tools, editor};
use crate::pages::{
    choices,
    common::{PageAction, device_button, tab_focus},
};
use crowbar_theme::typography::TextSize;
use crowbar_ui::{ButtonLabel, Icon, TEXT_LABEL, TEXT_SUPPORTING};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, Window, div, prelude::*, px, rgb};

const SMALLEST: TextSize = TextSize::STOPS[0];
const LARGEST: TextSize = TextSize::STOPS[TextSize::STOPS.len() - 1];

fn change(this: &mut Settings, size: TextSize, cx: &mut Context<Settings>) {
    editor::edit(this, cx, |state| state.set_text_size(size));
}

pub(super) struct Stepper {
    decrease: FocusHandle,
    value: FocusHandle,
    increase: FocusHandle,
}

impl Stepper {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            decrease: tab_focus(cx),
            value: tab_focus(cx),
            increase: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, window: &Window) -> bool {
        [&self.decrease, &self.value, &self.increase]
            .into_iter()
            .any(|focus| focus.is_focused(window))
    }

    pub(super) fn render(&self, current: TextSize, enabled: bool, tools: &Tools<'_, '_>) -> Div {
        let Tools { palette: p, window, cx } = *tools;
        let smaller = current.smaller();
        let larger = current.larger();
        let button = |focus: &FocusHandle, label: ButtonLabel, size: Option<TextSize>| {
            device_button(
                PageAction {
                    id: focus.into(),
                    focus,
                    label,
                    p,
                    primary: false,
                    enabled: enabled && size.is_some(),
                },
                window,
                cx,
                move |this, _, cx| {
                    if let Some(size) = size {
                        change(this, size, cx);
                    }
                },
            )
            .h(p.grow(24.))
            .w(px(28.))
        };
        let value = current.to_string();
        let readout = choices::control(&self.value, p, window, enabled)
            .role(Role::SpinButton)
            .aria_label("Text size")
            .aria_value(value.clone())
            .aria_numeric_value(f64::from(current.px()))
            .aria_min_numeric_value(f64::from(SMALLEST.px()))
            .aria_max_numeric_value(f64::from(LARGEST.px()))
            .aria_description(
                "Body text size for every theme and display. Left or Down makes text smaller. Right or Up makes it larger. Home sets 11 px, End sets 20 px.",
            )
            .p_0()
            .min_h(p.grow(24.))
            .min_w(p.grow(52.))
            .justify_center()
            .whitespace_nowrap()
            .child(value)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let size = match event.keystroke.key.as_str() {
                    "left" | "down" => smaller,
                    "right" | "up" => larger,
                    "home" => Some(SMALLEST),
                    "end" => Some(LARGEST),
                    _ => return,
                };
                cx.stop_propagation();
                if enabled
                    && !event.is_held
                    && let Some(size) = size.filter(|size| *size != current)
                {
                    change(this, size, cx);
                }
            }));
        let focus = self.value.clone();
        let stepper = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_none()
            .child(button(
                &self.decrease,
                ButtonLabel::icon(Icon::Minus, "Decrease text size"),
                smaller,
            ))
            .child(choices::activate(readout, enabled, cx, move |this, w, cx| {
                w.focus(&focus, cx);
                this.navigation.reveal = true;
                cx.notify();
            }))
            .child(button(
                &self.increase,
                ButtonLabel::icon(Icon::Plus, "Increase text size"),
                larger,
            ));
        let short = crate::layout::Layout::short(window);
        let stacked = choices::stacked(window);
        div()
            .debug_selector(|| "Text size".into())
            .flex()
            .items_center()
            .justify_between()
            .min_w_0()
            .gap_2()
            .px(px(9.))
            .py_1()
            .when(stacked, |d| d.flex_col().items_stretch().gap_1())
            .when(short, |d| d.py_0().gap_0())
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(p.interface.px(TEXT_LABEL))
                            .font_weight(p.interface.emphasis())
                            .child("Text size"),
                    )
                    .when(!short && !stacked, |d| {
                        d.child(
                            div()
                                .text_size(p.interface.px(TEXT_SUPPORTING))
                                .text_color(rgb(p.muted))
                                .child("For every theme and display."),
                        )
                    }),
            )
            .child(stepper)
            .map(|row| crate::scroll::target(row, !stacked && self.focused(window)))
    }
}
