// SPDX-License-Identifier: MIT
use super::*;
use crate::drawer::links::Unopened;
use crowbar_protocol::launcher::{FileRefusal, web_url_host};

impl AgentSurface {
    pub(super) fn link_notice(&self, column: f32, p: Palette, cx: &mut Context<Self>) -> Option<Div> {
        const COPY: &str = "copy-unopened-link";
        const DISMISS: &str = "dismiss-unopened-link";
        let (message, label, address) = match self.unopened_link()? {
            Unopened::Web(url) => (
                format!(
                    "Could not open {} in your browser. Try the link again, or copy it and paste it into your browser.",
                    web_url_host(url).unwrap_or(url)
                ),
                "Copy link",
                url.clone(),
            ),
            Unopened::File { path, reason } => {
                let message = match reason {
                    FileRefusal::Missing => format!("Could not find “{path}”. Check the path and try again."),
                    FileRefusal::Unavailable => {
                        format!("Could not open “{path}”. Check the path and your permissions.")
                    }
                };
                (message, "Copy path", path.clone())
            }
        };
        let (glyph, label) = if self.is_copied(COPY) {
            ("check", "Copied")
        } else {
            ("copy", label)
        };
        let copy = controls::button_frame(
            COPY.into(),
            label.into(),
            true,
            controls::button_colors(p, false),
            false,
            p,
        )
        .ml(px(-12.))
        .gap(px(5.))
        .hover(move |s| s.bg(rgb(style::hover_fill(p))))
        .child(icon(glyph, p.muted, 13.))
        .child(label)
        .child(self.control(COPY.into(), false))
        .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default());
        let dismiss = style::icon_button(DISMISS, "close", "Dismiss", true, p)
            .child(self.control(DISMISS.into(), false))
            .on_mouse_down(MouseButton::Left, |_, w, _| w.prevent_default());
        Some(
            div()
                .flex_none()
                .w(px(column - 2. * style::GUTTER))
                .mx_auto()
                .mb(px(4.))
                .pl(px(12.))
                .pr(px(4.))
                .py(px(4.))
                .rounded(px(style::RADIUS_M))
                .bg(rgb(style::block_fill(p)))
                .flex()
                .items_start()
                .gap(px(8.))
                .child(div().flex_none().pt(px(5.)).child(icon("alert", p.warning(), 16.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .pt(px(4.))
                        .flex()
                        .flex_col()
                        .items_start()
                        .child(
                            div()
                                .id("link-unopened")
                                .role(Role::Alert)
                                .aria_label(message.clone())
                                .w_full()
                                .max_h(p.grow(90.))
                                .overflow_y_scroll()
                                .text_size(p.interface.px(style::SMALL))
                                .line_height(p.interface.line(18.))
                                .text_color(rgb(p.text))
                                .child(message),
                        )
                        .child(activate_button(
                            copy,
                            move |this, _, cx| this.copy_code(COPY.into(), address.clone(), cx),
                            cx,
                        )),
                )
                .child(activate_button(
                    dismiss,
                    |this, w, cx| {
                        this.dismiss_unopened_link(cx);
                        this.focus_composer(w, cx);
                    },
                    cx,
                )),
        )
    }
}
