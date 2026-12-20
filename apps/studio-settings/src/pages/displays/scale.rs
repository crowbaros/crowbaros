use super::DisplaysData;
use crate::Settings;
use crate::displays::{MAX_SCALE, MIN_SCALE, SCALE_PRESETS, SCALE_STEP, format_scale, scale_percent};
use crate::pages::choices;
use crate::pages::common::{PageAction, device_button, tab_focus, toggled};
use crate::theme::Palette;
use crowbar_ui::{ButtonLabel, Icon, TEXT_LABEL};
use gpui::{Context, Div, FocusHandle, KeyDownEvent, Role, Window, div, prelude::*, px, rgb};

pub(super) struct Scale {
    decrease: FocusHandle,
    value: FocusHandle,
    increase: FocusHandle,
    presets: [FocusHandle; SCALE_PRESETS.len()],
}

impl Scale {
    pub(super) fn new(cx: &mut Context<Settings>) -> Self {
        Self {
            decrease: tab_focus(cx),
            value: tab_focus(cx),
            increase: tab_focus(cx),
            presets: SCALE_PRESETS.map(|_| tab_focus(cx)),
        }
    }

    pub(super) fn is_focused(&self, window: &Window) -> bool {
        [&self.decrease, &self.value, &self.increase]
            .into_iter()
            .chain(&self.presets)
            .any(|f| f.is_focused(window))
    }

    pub(super) fn render(
        &self,
        data: &DisplaysData,
        enabled: bool,
        p: Palette,
        window: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let selected = data.selected;
        let current = data.outputs[selected].scale;
        let lower = (current.clamp(MIN_SCALE, MAX_SCALE) - SCALE_STEP).max(MIN_SCALE);
        let higher = (current.clamp(MIN_SCALE, MAX_SCALE) + SCALE_STEP).min(MAX_SCALE);
        let button = |focus: &FocusHandle, label: ButtonLabel, scale: i32, available: bool| {
            device_button(
                PageAction {
                    id: focus.into(),
                    focus,
                    label,
                    p,
                    primary: false,
                    enabled: enabled && available,
                },
                window,
                cx,
                move |this, _, cx| this.pages.displays.apply_scale(selected, scale, cx),
            )
            .h(p.grow(24.))
        };
        let value = format_scale(current);
        let readout = choices::control(&self.value, p, window, enabled)
            .role(Role::SpinButton)
            .aria_label("Scale")
            .aria_value(value.clone())
            .aria_numeric_value(scale_percent(current) as f64)
            .aria_min_numeric_value(scale_percent(MIN_SCALE) as f64)
            .aria_max_numeric_value(scale_percent(MAX_SCALE) as f64)
            .aria_numeric_value_step(scale_percent(SCALE_STEP) as f64)
            .aria_description("Left or Down lowers scale. Right or Up raises it. Home sets 100%, End sets 300%.")
            .p_0()
            .min_h(p.grow(24.))
            .min_w(p.grow(52.))
            .justify_center()
            .child(value)
            .on_key_down(cx.listener(move |this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.modifiers.modified() {
                    return;
                }
                let scale = match event.keystroke.key.as_str() {
                    "left" | "down" => lower,
                    "right" | "up" => higher,
                    "home" => MIN_SCALE,
                    "end" => MAX_SCALE,
                    _ => return,
                };
                cx.stop_propagation();
                if enabled
                    && !event.is_held
                    && (current != scale || matches!(event.keystroke.key.as_str(), "home" | "end"))
                {
                    this.pages.displays.apply_scale(selected, scale, cx);
                }
            }));
        let focus = self.value.clone();
        let stepper = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_none()
            .child(
                button(
                    &self.decrease,
                    ButtonLabel::icon(Icon::Minus, "Decrease scale"),
                    lower,
                    lower < current,
                )
                .w(px(28.)),
            )
            .child(choices::activate(readout, enabled, cx, move |this, w, cx| {
                w.focus(&focus, cx);
                this.navigation.reveal = true;
                cx.notify();
            }))
            .child(
                button(
                    &self.increase,
                    ButtonLabel::icon(Icon::Plus, "Increase scale"),
                    higher,
                    higher > current,
                )
                .w(px(28.)),
            );
        let presets = SCALE_PRESETS.into_iter().zip(&self.presets).map(|(scale, focus)| {
            let label = format_scale(scale);
            let selected = current == scale;
            let face = if selected {
                ButtonLabel::leading(Icon::Check, label.clone())
            } else {
                label.clone().into()
            };
            button(focus, face, scale, true)
                .aria_label(format!("Set scale to {label}"))
                .aria_toggled(toggled(selected))
                .gap(px(2.))
                .min_w(p.grow(60.))
                .when(selected, |b| {
                    b.bg(rgb(p.surface_elevated))
                        .text_color(rgb(crowbar_ui::compact::signal(p)))
                })
        });
        div()
            .debug_selector(|| "Scale".into())
            .flex()
            .items_center()
            .justify_between()
            .min_w_0()
            .gap_2()
            .px(px(9.))
            .py_1()
            .when(choices::stacked(window), |d| d.flex_col().items_stretch().gap_1())
            .child(
                div()
                    .text_size(p.interface.px(TEXT_LABEL))
                    .font_weight(p.interface.emphasis())
                    .child("Scale"),
            )
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(stepper)
                    .child(div().min_w_0().flex().flex_wrap().gap_1().children(presets)),
            )
    }
}
