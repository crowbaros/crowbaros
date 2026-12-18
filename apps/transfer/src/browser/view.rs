// SPDX-License-Identifier: MIT

use super::{Action, Operation, TransferApp};
use crate::Control;
use crowbar_ui::{ButtonVariant, action_button};
use gpui::{Context, Div, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb};

impl TransferApp {
    fn drop_button(
        &mut self,
        action: Action,
        label: impl Into<SharedString>,
        variant: ButtonVariant,
        enabled: bool,
        window: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let id = SharedString::from(format!("browser-{action:?}"));
        let focus = self.controls.handle(Control::Browser(action.clone()), cx);
        let entity = cx.weak_entity();
        action_button(
            id,
            &focus,
            label.into(),
            self.palette,
            window,
            variant,
            enabled,
            move |_, cx| {
                let _ = entity.update(cx, |app, cx| app.browser_action(action.clone(), cx));
            },
        )
        .flex_none()
    }

    pub(crate) fn browser_view(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let active = self.browser.status.active;
        let busy = self.browser.busy();
        if self.browser.operation == Operation::Stopping {
            return div().child("Stopping Browser Drop…");
        }
        let mut head = div().flex().items_center().justify_between().gap_2().child(
            div().font_weight(p.interface.emphasis()).child(if active {
                "Browser Drop is active"
            } else {
                "Browser Drop is off"
            }),
        );
        if self.browser.owner.is_some() {
            head = head.child(self.drop_button(Action::Stop, "Stop sharing", ButtonVariant::Danger, true, window, cx));
        } else if !active {
            head = head.child(self.drop_button(
                Action::Start,
                if busy { "Starting…" } else { "Start sharing" },
                ButtonVariant::Primary,
                !busy && self.browser.selected.is_some(),
                window,
                cx,
            ));
        }
        let mut panel = div().w_full().flex_none().flex().flex_col().gap_3().child(head);
        if let Some(owner) = &self.browser.owner {
            let link = owner.session.url().0.clone();
            let code = owner.code.render();
            let compact = window.viewport_size().width < px(640.);
            let mut card = div()
                .flex()
                .items_center()
                .gap_4()
                .p_4()
                .rounded(px(12.))
                .bg(rgb(p.surface))
                .when(compact, gpui::Styled::flex_col)
                .child(
                    div()
                        .id("browser-drop-code")
                        .role(Role::Image)
                        .aria_label("QR code for the private Browser Drop link")
                        .flex_none()
                        .child(code),
                );
            let mut details = div().flex_1().min_w_0().flex().flex_col().gap_2()
                .child(div().font_weight(p.interface.emphasis()).child("Scan to connect"))
                .child("Use a browser on this network. Sharing stops after five minutes of inactivity or when you close Transfer.");
            let mut address = div()
                .font(p.mono.font())
                .text_size(p.mono.px(12.))
                .text_color(rgb(p.muted));
            for part in link.as_bytes().chunks(30) {
                address = address.child(div().child(String::from_utf8_lossy(part).into_owned()));
            }
            details = details.child(address).child(div().flex().child(self.drop_button(
                Action::Copy,
                "Copy link",
                ButtonVariant::Secondary,
                true,
                window,
                cx,
            )));
            card = card.child(details);
            panel = panel
                .child(card)
                .child(self.browser_uploads())
                .child(self.staged_files(window, cx));
        } else if active {
            panel = panel.child("Use the Transfer window that started sharing to manage this session.");
        } else {
            panel = panel
                .child("Send files or text from a nearby browser. Choose which files the other device can download.")
                .child(self.interfaces(window, cx));
        }
        panel.child(div().text_color(rgb(p.muted)).text_size(p.interface.px(13.)).child(
            "Use a trusted network. Anyone with the link can send and download shared files over unencrypted HTTP.",
        ))
    }

    fn interfaces(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut list = div()
            .flex()
            .flex_col()
            .p_3()
            .rounded(px(12.))
            .bg(rgb(p.surface))
            .gap_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(p.interface.emphasis()).child("Network interface"))
                    .child(self.drop_button(
                        Action::Refresh,
                        "Refresh",
                        ButtonVariant::Ghost,
                        !self.browser.busy(),
                        window,
                        cx,
                    )),
            );
        if self.browser.interfaces.is_empty() {
            return list.child("Connect to a local network, then refresh.");
        }
        for item in self.browser.interfaces.clone() {
            let selected = Some(item.address) == self.browser.selected;
            let name = format!("{}  ·  {}", item.name, item.address);
            list = list.child(
                self.drop_button(
                    Action::Interface(item.address),
                    name,
                    if selected {
                        ButtonVariant::Primary
                    } else {
                        ButtonVariant::Secondary
                    },
                    !self.browser.busy(),
                    window,
                    cx,
                )
                .role(Role::RadioButton)
                .aria_toggled(selected.into()),
            );
        }
        list
    }

    fn staged_files(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let mut items = div().flex().flex_col().gap_2().child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .child(div().font_weight(p.interface.emphasis()).child("Shared downloads"))
                .child(self.drop_button(
                    Action::Add,
                    "Add files…",
                    ButtonVariant::Secondary,
                    !self.browser.busy(),
                    window,
                    cx,
                )),
        );
        if self.browser.staged.is_empty() {
            return items.child(div().text_color(rgb(p.muted)).child("No files shared for download."));
        }
        for file in self.browser.staged.clone() {
            let remove = self
                .drop_button(
                    Action::Remove(file.id),
                    "Remove",
                    ButtonVariant::Secondary,
                    !self.browser.busy(),
                    window,
                    cx,
                )
                .aria_label(format!("Stop sharing {}", file.name));
            items = items.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().min_w_0().truncate().child(file.name))
                    .child(
                        div()
                            .text_color(rgb(p.muted))
                            .text_size(p.interface.px(12.))
                            .child(bytes(file.length)),
                    )
                    .child(remove),
            );
        }
        items
    }

    fn browser_uploads(&self) -> Div {
        let mut rows = div().flex().flex_col().gap_2();
        for (id, upload) in &self.browser.uploads {
            let fraction = if upload.total == 0 {
                1.0
            } else {
                (upload.received as f32 / upload.total as f32).clamp(0.0, 1.0)
            };
            let detail = format!("{} of {}", bytes(upload.received), bytes(upload.total));
            rows = rows.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().flex_1().min_w_0().truncate().child(upload.name.clone()))
                            .child(detail.clone()),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("browser-upload-{id}")))
                            .role(Role::ProgressIndicator)
                            .aria_label(format!("Receiving {}", upload.name))
                            .aria_value(detail)
                            .h(px(5.))
                            .rounded_full()
                            .bg(rgb(self.palette.line))
                            .child(
                                div()
                                    .h_full()
                                    .w(gpui::relative(fraction))
                                    .rounded_full()
                                    .bg(rgb(self.palette.accent)),
                            ),
                    ),
            );
        }
        rows
    }
}

fn bytes(count: u64) -> String {
    if count < 1024 {
        return format!("{count} B");
    }
    let mut value = count as f64;
    for unit in ["KiB", "MiB", "GiB", "TiB", "PiB", "EiB"] {
        value /= 1024.;
        if value < 1024. {
            return format!("{value:.1} {unit}");
        }
    }
    format!("{count} B")
}
