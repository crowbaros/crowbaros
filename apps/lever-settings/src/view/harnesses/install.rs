// SPDX-License-Identifier: MIT
use crate::state::PendingConfirm;
use crate::view::LeverSettingsView;
use crate::view::widgets::{WidgetCtx, message, subtle_button};
use crowbar_ui::{RADIUS_CONTROL, TEXT_BODY, UiPalette};
use gpui::{Context, Div, FontWeight, Window, div, prelude::*, px, rgb};

pub(super) fn confirmation(
    view: &LeverSettingsView,
    palette: UiPalette,
    window: &Window,
    cx: &mut Context<LeverSettingsView>,
) -> Option<Div> {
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
    let mut source = format!("Download from {origin}");
    if *needs_root {
        source.push_str("\nYou’ll be asked before any action runs as root.");
    }
    Some(
        div()
            .flex_none()
            .mx(px(16.))
            .mt(px(12.))
            .p(px(12.))
            .rounded(px(RADIUS_CONTROL))
            .bg(rgb(palette.canvas))
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(palette.text))
                    .font_weight(FontWeight::SEMIBOLD)
                    .line_clamp(2)
                    .child(question),
            )
            .child(message("install-source", source, palette.text))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(8.))
                    .pt(px(4.))
                    .child(subtle_button(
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
                    ))
                    .child(subtle_button(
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
                    )),
            ),
    )
}
