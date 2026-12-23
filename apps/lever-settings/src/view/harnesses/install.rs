// SPDX-License-Identifier: MIT
use crate::state::{InstallFailure, PendingConfirm};
use crate::view::LeverSettingsView;
use crate::view::widgets::{WidgetCtx, message, subtle_button};
use crowbar_ui::{FONT_MONO, RADIUS_CONTROL, TEXT_BODY, TEXT_TECHNICAL, UiPalette};
use gpui::{Context, Div, FontWeight, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(super) fn confirmation(
    view: &LeverSettingsView,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Option<Stateful<Div>> {
    let PendingConfirm::Install {
        expected,
        origin,
        needs_root,
        ..
    } = view.state.confirm.as_ref()?
    else {
        return None;
    };
    let cancel = view.focus_for("confirm-cancel", cx);
    let install = view.focus_for("confirm-accept", cx);
    let question = if expected.enabled {
        format!("Install {}?", expected.name)
    } else {
        format!("Install and switch on {}?", expected.name)
    };
    let mut source = format!("From {origin}");
    if *needs_root {
        source.push_str("\nYou’ll be asked before any action runs as root.");
    }
    Some(
        div()
            .id("confirm-install")
            .role(Role::AlertDialog)
            .aria_label(question.clone())
            .flex_none()
            .mx(px(16.))
            .mt(px(8.))
            .px(px(12.))
            .py(px(6.))
            .rounded(px(RADIUS_CONTROL))
            .bg(rgb(palette.canvas))
            .flex()
            .flex_col()
            .gap(px(4.))
            .child(
                message("install-source", source, palette.text, palette)
                    .font_family(FONT_MONO)
                    .text_size(palette.mono.px(TEXT_TECHNICAL))
                    .line_height(palette.mono.line(16.)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_size(palette.interface.px(TEXT_BODY))
                            .text_color(rgb(palette.text))
                            .font_weight(FontWeight::SEMIBOLD)
                            .line_height(palette.interface.line(16.))
                            .line_clamp(3)
                            .child(question),
                    )
                    .child(
                        subtle_button(
                            "confirm-cancel",
                            "Cancel",
                            false,
                            false,
                            true,
                            WidgetCtx::new(&cancel, cancel.is_focused(window), palette),
                            view.action_cb(cx, |this, _, cx| {
                                this.state.cancel_confirm();
                                cx.notify();
                            }),
                        )
                        .px(px(8.)),
                    )
                    .child(
                        subtle_button(
                            "confirm-accept",
                            "Install",
                            true,
                            false,
                            view.state.connected,
                            WidgetCtx::new(&install, install.is_focused(window), palette),
                            view.action_cb(cx, |this, w, cx| {
                                if this.state.execute_confirm(this.backend.as_ref()) {
                                    this.discard_editor(cx);
                                    this.focus_harness(w, cx);
                                    this.spawn_install(cx);
                                }
                                cx.notify();
                            }),
                        )
                        .px(px(8.)),
                    ),
            ),
    )
}

pub(super) fn failure(
    view: &LeverSettingsView,
    failure: &InstallFailure,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Div {
    let dismiss = view.focus_for("install-dismiss", cx);
    let explanation = match failure.detail.split_once('\n') {
        Some((summary, url)) if url.starts_with("https://") && !url.contains(char::is_whitespace) => {
            crate::view::widgets::status_text("install-failure", &failure.detail, palette.text, palette)
                .flex()
                .flex_col()
                .gap(px(6.))
                .child(summary.to_owned())
                .child(
                    div()
                        .font_family(FONT_MONO)
                        .text_size(palette.mono.px(TEXT_TECHNICAL))
                        .text_color(rgb(palette.muted))
                        .child(url.to_owned()),
                )
        }
        _ => message("install-failure", failure.detail.clone(), palette.text, palette),
    };
    div()
        .flex_none()
        .mx(px(16.))
        .mt(px(12.))
        .px(px(12.))
        .py(px(8.))
        .rounded(px(RADIUS_CONTROL))
        .bg(rgb(palette.danger).opacity(0.08))
        .flex()
        .flex_col()
        .gap(px(4.))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(crate::view::icons::Icon::Warning.draw(16., palette.danger))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_size(palette.interface.px(TEXT_BODY))
                        .text_color(rgb(palette.text))
                        .font_weight(FontWeight::SEMIBOLD)
                        .line_clamp(2)
                        .child(format!("{} was not installed", failure.name)),
                )
                .child(crate::view::widgets::ghost_action(
                    "install-dismiss",
                    "Dismiss",
                    false,
                    true,
                    WidgetCtx::new(&dismiss, dismiss.is_focused(window), palette),
                    view.action_cb(cx, |this, w, cx| {
                        this.state.install.dismiss_failure();
                        this.focus_detail(w, cx);
                        cx.notify();
                    }),
                )),
        )
        .child(explanation.ml(px(24.)))
}
