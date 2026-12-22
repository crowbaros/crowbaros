// SPDX-License-Identifier: MIT

use super::{Action, Operation, Panel};
use crate::view::numbered;
use crowbar_ui::{ButtonVariant, action_button};
use gpui::{Context, Div, Role, SharedString, Stateful, Window, div, prelude::*, px, rgb};

fn status(id: &'static str, message: &'static str) -> Stateful<Div> {
    div().id(id).role(Role::Status).aria_label(message).child(message)
}

impl Render for Panel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.prune_handles();
        self.browser_view(window, cx)
    }
}

impl Panel {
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
        let focus = enabled.then(|| self.controls.handle(action.clone(), cx));
        let entity = cx.weak_entity();
        action_button(
            id,
            focus.as_ref(),
            label.into(),
            self.palette,
            window,
            variant,
            enabled,
            move |_, cx| {
                let _ = entity.update(cx, |panel, cx| panel.browser_action(action.clone(), cx));
            },
        )
        .flex_none()
        .map(|button| crowbar_ui::scroll::target(button, focus.as_ref().is_some_and(|f| f.is_focused(window))))
    }

    fn browser_view(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let active = self.status.active && self.operation != Operation::Starting;
        let busy = self.busy();
        if self.operation == Operation::Stopping {
            return div().child(status("browser-state", "Stopping Browser Drop…"));
        }
        let state = if active {
            "Browser Drop is active"
        } else {
            "Browser Drop is off"
        };
        let mut head = div()
            .flex()
            .items_center()
            .justify_between()
            .gap_2()
            .child(status("browser-state", state).font_weight(p.interface.emphasis()));
        if self.owner.is_some() {
            head = head.child(self.drop_button(Action::Stop, "Stop sharing", ButtonVariant::Danger, true, window, cx));
        } else if !active {
            head = head.child(self.drop_button(
                Action::Start,
                if busy { "Starting…" } else { "Start sharing" },
                ButtonVariant::Primary,
                self.connected && !busy && self.selected.is_some(),
                window,
                cx,
            ));
        }
        let mut panel = div().w_full().flex_none().flex().flex_col().gap_3().child(head);
        if let Some(status) = self.error.as_ref().or(self.notice.as_ref()) {
            panel = panel.child(
                div()
                    .id("browser-status")
                    .role(if self.error.is_some() {
                        Role::Alert
                    } else {
                        Role::Status
                    })
                    .aria_label(status.clone())
                    .text_color(rgb(if self.error.is_some() { p.danger } else { p.muted }))
                    .child(status.clone()),
            );
        }
        if let Some(owner) = &self.owner {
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
                .when(!self.uploads.is_empty(), |panel| panel.child(self.browser_uploads()))
                .child(self.staged_files(window, cx));
        } else if active {
            panel = panel.child(status(
                "browser-owner",
                "Use the Transfer window that started sharing to manage this session.",
            ));
        } else {
            panel = panel
                .child("Send files or text from a nearby browser. Choose which files the other device can download.")
                .child(self.interface_list(window, cx));
        }
        let warning =
            "Use a trusted network. Anyone with the link can send and download shared files over unencrypted HTTP.";
        panel.child(
            div()
                .id("browser-warning")
                .role(Role::Note)
                .aria_label(warning)
                .text_color(rgb(p.muted))
                .text_size(p.interface.px(13.))
                .child(warning),
        )
    }

    fn interface_list(&mut self, window: &Window, cx: &mut Context<Self>) -> Div {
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
                        !self.busy(),
                        window,
                        cx,
                    )),
            );
        if self.interfaces.is_empty() {
            return list.child(status("no-interface", "Connect to a local network, then refresh."));
        }
        for item in self.interfaces.clone() {
            let selected = Some(item.address) == self.selected;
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
                    !self.busy(),
                    window,
                    cx,
                )
                .role(Role::RadioButton)
                .aria_toggled(selected.into()),
            );
        }
        list
    }

    fn staged_files(&mut self, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let title = "Shared downloads";
        let mut items = div()
            .id("shared-downloads")
            .role(Role::Group)
            .aria_label(title)
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(12.))
            .p_3()
            .border_2()
            .border_color(rgb(p.surface))
            .bg(rgb(p.surface))
            .when(!self.busy(), |items| {
                items
                    .drag_over::<gpui::ExternalPaths>(move |style, _, _, _| style.border_color(rgb(p.accent)))
                    .on_drop(cx.listener(|panel, files: &gpui::ExternalPaths, _, cx| {
                        if !panel.busy() && !files.paths().is_empty() {
                            panel.stage_paths(files.paths().to_vec(), cx);
                        }
                    }))
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().font_weight(p.interface.emphasis()).child(title))
                    .child(self.drop_button(
                        Action::Add,
                        "Add files…",
                        ButtonVariant::Secondary,
                        !self.busy(),
                        window,
                        cx,
                    )),
            );
        if self.staged.is_empty() {
            return items
                .child(status("no-downloads", "Drop files here to share them for download.").text_color(rgb(p.muted)));
        }
        for (index, file) in self.staged.clone().into_iter().enumerate() {
            let name = numbered(&file.name, index, self.staged.len());
            let length = bytes(file.length);
            let remove = self
                .drop_button(
                    Action::Remove(file.id),
                    "Remove",
                    ButtonVariant::Secondary,
                    !self.busy(),
                    window,
                    cx,
                )
                .aria_label(format!("Stop sharing {name}"))
                .aria_description(length.clone());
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
                            .child(length),
                    )
                    .child(remove),
            );
        }
        items
    }

    fn browser_uploads(&self) -> Div {
        let mut rows = div().flex().flex_col().gap_2();
        for (index, (id, upload)) in self.uploads.iter().enumerate() {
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
                            .aria_label(numbered(
                                &format!("Receiving {}", upload.name),
                                index,
                                self.uploads.len(),
                            ))
                            .aria_value(detail)
                            .aria_numeric_value(upload.received as f64)
                            .aria_min_numeric_value(0.)
                            .aria_max_numeric_value(upload.total as f64)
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
