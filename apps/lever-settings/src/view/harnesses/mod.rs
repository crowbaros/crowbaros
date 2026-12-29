// SPDX-License-Identifier: MIT

mod access;
pub(super) use access::AccessEditor;
mod detail;
mod install;
mod models;
mod rail;
mod variables;
mod wizard;

use crate::state::{ACCENT_SWATCHES, LeverSettingsState, parse_hex_color};
use crate::view::LeverSettingsView;
use crate::view::widgets::{
    WidgetCtx, attach_activation_custom_border, disconnected_notice, ghost_action, subtle_button,
};
use crowbar_ui::{RADIUS_CARD, TEXT_BODY, UiPalette};
use detail::render_instance_detail;
use gpui::{Context, Div, FontWeight, IntoElement, Role, Window, div, prelude::*, px, rgb};
use rail::render_left_rail;
use wizard::render_add_wizard;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Detail {
    Setup,
    Models,
    Environment,
}

impl Detail {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Setup => "Setup",
            Self::Models => "Models",
            Self::Environment => "Environment",
        }
    }

    pub(super) fn tab_key(self) -> String {
        format!("instance-tab-{}", self.label())
    }
}

pub(crate) fn render_harnesses(
    view: &LeverSettingsView,
    state: &LeverSettingsState,
    palette: UiPalette,
    window: &mut Window,
    cx: &mut Context<LeverSettingsView>,
) -> impl IntoElement {
    let connected = state.connected;
    if let Some(wizard) = state.add_wizard.as_ref() {
        return div()
            .size_full()
            .flex()
            .flex_col()
            .gap(px(12.))
            .when(!connected, |d| {
                d.child(disconnected_notice(state.connection_error.as_deref(), palette))
            })
            .child(render_add_wizard(view, wizard, connected, palette, window, cx));
    }
    let add_top_focus = view.focus_for("harnesses-add-top", cx);
    let add_top_focused = add_top_focus.is_focused(window);
    let check_focus = view.focus_for("harnesses-check-again", cx);
    let check_focused = check_focus.is_focused(window);

    let mut content = div()
        .size_full()
        .max_w(px(crate::view::widgets::PAGE_WIDTH))
        .flex()
        .flex_col()
        .gap(px(16.))
        .child(
            div()
                .flex_none()
                .w_full()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(crate::view::widgets::page_title("Harnesses", palette).flex_none())
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .px(px(8.))
                        .when_some(state.harness_notice(), |d, notice| {
                            d.child(crate::view::widgets::message(
                                "notice-detail",
                                notice.to_owned(),
                                palette.muted,
                                palette,
                            ))
                        }),
                )
                .child(ghost_action(
                    "harnesses-check-again",
                    if state.checking {
                        "Checking…"
                    } else {
                        "Check harnesses"
                    },
                    false,
                    connected && !state.checking,
                    WidgetCtx::new(&check_focus, check_focused, palette),
                    view.action_cb(cx, |this, _, cx| this.spawn_check_again(false, cx)),
                ))
                .child(subtle_button(
                    "harnesses-add-top",
                    "Add harness",
                    false,
                    false,
                    connected,
                    WidgetCtx::new(&add_top_focus, add_top_focused, palette),
                    view.action_cb(cx, |this, window, cx| {
                        this.open_add_wizard(window, cx);
                        cx.notify();
                    }),
                )),
        );
    if !connected {
        let status = disconnected_notice(state.connection_error.as_deref(), palette);
        if state.snapshot().instances.is_empty() {
            return content.child(
                div().flex_1().flex().items_center().justify_center().pb(px(48.)).child(
                    status
                        .max_w(palette.grow(if state.connection_error.is_some() { 448. } else { 240. }))
                        .justify_center(),
                ),
            );
        }
        content = content.child(status);
    }
    if state.snapshot().instances.is_empty() {
        return content.when(connected, |d| {
            d.child(
                div()
                    .p(px(20.))
                    .rounded(px(RADIUS_CARD))
                    .bg(rgb(palette.surface))
                    .text_size(palette.interface.px(TEXT_BODY))
                    .text_color(rgb(palette.text))
                    .child("Choose Add harness to set up your first instance."),
            )
        });
    }
    content.child(
        div()
            .flex_1()
            .min_h_0()
            .w_full()
            .flex()
            .gap(px(12.))
            .child(render_left_rail(view, state, palette, window, cx))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .when_some(state.selected_instance(), |d, inst| {
                        d.child(render_instance_detail(view, state, inst, palette, window, cx))
                    }),
            ),
    )
}

pub(super) struct ColorStripSpec<'a> {
    pub(super) id_prefix: &'static str,
    pub(super) current_hex: &'a str,
    pub(super) input: gpui::Entity<crowbar_ui::TextInput>,
    pub(super) enabled: bool,
}

pub(super) fn render_inline_color_strip(
    view: &LeverSettingsView,
    strip: ColorStripSpec<'_>,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
    on_pick: impl Fn(&mut LeverSettingsView, &'static str, &mut Window, &mut Context<LeverSettingsView>) + Copy + 'static,
) -> Div {
    let mut swatches = div().flex().items_center().gap(px(6.));
    for (name, hex) in ACCENT_SWATCHES {
        let color_u32 = parse_hex_color(hex).unwrap_or(0x49d7e8);
        let active = strip.current_hex.eq_ignore_ascii_case(hex);
        let hex_val = *hex;
        let sw_id = format!("{}-{name}", strip.id_prefix);
        let sw_focus = view.focus_for(&sw_id, cx);
        let sw_focused = sw_focus.is_focused(window);
        let dot = div()
            .id(sw_id)
            .role(Role::RadioButton)
            .aria_label(format!("Accent colour {name}"))
            .aria_selected(active)
            .size(px(26.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .child(div().size(px(18.)).rounded_full().bg(rgb(color_u32)))
            .border_2()
            .border_color(rgb(if sw_focused && strip.enabled {
                palette.focus
            } else if active {
                palette.text
            } else {
                palette.surface
            }))
            .when(sw_focused && strip.enabled, gpui::Styled::border_dashed)
            .when(strip.enabled, |d| d.cursor_pointer().hover(|s| s.opacity(0.85)));
        swatches = swatches.child(attach_activation_custom_border(
            dot,
            &sw_focus,
            sw_focused,
            strip.enabled,
            false,
            view.action_cb(cx, move |this, window, cx| on_pick(this, hex_val, window, cx)),
        ));
    }

    div()
        .w_full()
        .py(px(8.0))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .text_size(palette.interface.px(TEXT_BODY))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(rgb(palette.text))
                .child("Accent colour"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .flex_wrap()
                .child(swatches)
                .child(crate::view::widgets::input_field(strip.input).w(palette.grow(96.))),
        )
}
