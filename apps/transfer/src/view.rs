// SPDX-License-Identifier: MIT

use super::{
    BackTab, BrowserDrop, Compose, Control, Page, Pick, PickFolders, Quit, Recent, Refresh, Send, Settings, Tab,
    TransferApp, control_id, model,
};
use chrono::{DateTime, Local};
use crowbar_actions::time_format::{self, TimeFormat};
use crowbar_protocol::transfer::{Peer, Progress, SendOutcome, TransferRecord};
use crowbar_ui::{
    ButtonLabel,
    ButtonVariant::{self, Ghost, Primary, Secondary},
    Icon, TextInput, UiPalette, action_button, badge, bind_activate, card, divider, scroll, section_header, titlebar,
    toggle_pill, window_controls,
};
use gpui::{Context, Div, Entity, Focusable, Role, SharedString, Stateful, Window, div, prelude::*, px, relative, rgb};

fn panel(p: UiPalette, w: &Window) -> Div {
    card(p).when(w.viewport_size().height < px(600.), |d| d.p_3().gap_2())
}

fn row() -> Div {
    div().flex().items_center().gap_2().flex_none()
}

fn stack() -> Div {
    div().flex().flex_col().flex_none().gap_2()
}

fn caption(p: UiPalette, text: impl Into<SharedString>) -> Div {
    div()
        .text_size(p.interface.px(12.))
        .text_color(rgb(p.muted))
        .child(text.into())
}

pub(super) fn numbered(name: &str, index: usize, count: usize) -> String {
    if count > 1 {
        format!("{name} · {} of {count}", index + 1)
    } else {
        name.to_owned()
    }
}

fn field(name: &'static str, input: &Entity<TextInput>, w: &Window, cx: &Context<TransferApp>) -> Div {
    let focused = input.read(cx).focus_handle(cx).is_focused(w);
    scroll::target(stack().gap_1().child(name).child(input.clone()), focused)
}

fn size(bytes: u64) -> String {
    if bytes < 1000 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64;
    for unit in ["KB", "MB", "GB", "TB", "PB", "EB"] {
        value /= 1000.;
        if value < 1000. {
            return format!("{value:.1} {unit}");
        }
    }
    format!("{bytes} B")
}

fn timestamp(seconds: u64, format: TimeFormat) -> String {
    i64::try_from(seconds)
        .ok()
        .and_then(DateTime::from_timestamp_secs)
        .map_or_else(
            || "Time unavailable".into(),
            |at| {
                let at = at.with_timezone(&Local);
                format!("{} · {}", at.format("%b %-d, %Y"), time_format::clock(format, &at))
            },
        )
}

fn short_fingerprint(pin: &str) -> String {
    if pin.is_ascii() && pin.len() > 16 {
        format!("{}…{}", &pin[..8], &pin[pin.len() - 8..])
    } else {
        pin.to_owned()
    }
}

fn fingerprint(pin: &str, p: UiPalette) -> Div {
    let mut full = row().gap_2().flex_wrap().font(p.mono.font()).text_size(p.mono.px(12.));
    for group in pin.as_bytes().chunks(8) {
        full = full.child(String::from_utf8_lossy(group).into_owned());
    }
    stack().gap_1().child(caption(p, "Certificate fingerprint")).child(full)
}

fn description(model: &str, kind: &str) -> String {
    [model, kind]
        .into_iter()
        .filter(|item| !item.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

fn preview(text: &str) -> String {
    if text.len() > 1024 {
        format!("{}…", &text[..text.floor_char_boundary(1024)])
    } else {
        text.to_owned()
    }
}

fn contents(record: &TransferRecord) -> String {
    record.text.as_deref().map_or_else(
        || format!("{} · {}", size(record.total_bytes), record.paths.join(", ")),
        preview,
    )
}

fn payload(record: &TransferRecord, p: UiPalette) -> Div {
    if let Some(text) = &record.text {
        return stack()
            .rounded(px(8.))
            .p_3()
            .bg(rgb(p.canvas))
            .child(div().child(preview(text)))
            .when(text.len() > 1024, |d| {
                d.child(caption(p, "Showing the first 1 KiB of text"))
            });
    }
    let count = record.paths.len();
    let unit = if count == 1 { "file" } else { "files" };
    stack()
        .gap_1()
        .child(caption(p, format!("{count} {unit} · {}", size(record.total_bytes))))
        .children(record.paths.iter().map(|path| {
            row()
                .child(p.icon(Icon::File, p.muted, 16.).flex_none())
                .child(div().min_w_0().flex_1().child(path.clone()))
        }))
}

impl TransferApp {
    fn button(
        &mut self,
        control: Control,
        label: impl Into<ButtonLabel>,
        variant: ButtonVariant,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let focus = enabled.then(|| self.controls.handle(control.clone(), cx));
        let entity = cx.weak_entity();
        let reveal = !matches!(control, Control::Page(_)) && focus.as_ref().is_some_and(|handle| handle.is_focused(w));
        let button = action_button(
            control_id(&control),
            focus.as_ref(),
            label,
            self.palette,
            w,
            variant,
            enabled,
            move |w, cx| {
                let _ = entity.update(cx, |app, cx| app.execute(control.clone(), w, cx));
            },
        )
        .flex_none();
        scroll::target(button, reveal)
    }

    fn switch(
        &mut self,
        control: Control,
        label: &'static str,
        on: bool,
        enabled: bool,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let p = self.palette;
        let focus = enabled.then(|| self.controls.handle(control.clone(), cx));
        let focused = focus.as_ref().is_some_and(|handle| handle.is_focused(w));
        let entity = cx.weak_entity();
        let toggle = row()
            .id(control_id(&control))
            .role(Role::Switch)
            .aria_label(label)
            .aria_toggled(on.into())
            .aria_disabled(!enabled)
            .when_some(focus.as_ref(), gpui::InteractiveElement::track_focus)
            .justify_between()
            .h(p.grow(40.))
            .px_2()
            .rounded(px(10.))
            .border_2()
            .border_color(rgb(if focused { p.focus } else { p.canvas }))
            .when(focused, gpui::Styled::border_dashed)
            .bg(rgb(p.canvas))
            .when(enabled, |d| d.cursor_pointer().hover(gpui::Styled::underline))
            .when(!enabled, |d| d.opacity(0.5))
            .child(div().font_weight(p.interface.emphasis()).child(label))
            .child(toggle_pill(on, p));
        scroll::target(
            bind_activate(toggle, enabled, move |w, cx| {
                let _ = entity.update(cx, |app, cx| app.execute(control.clone(), w, cx));
            }),
            focused,
        )
    }

    fn review(&mut self, w: &Window, cx: &mut Context<Self>) -> Option<Stateful<Div>> {
        let record = self.model.pending.first()?.clone();
        let p = self.palette;
        let details = description(&record.model, &record.device_type);
        let enabled = !self.session.submitting;
        let trust = self.trust_pending.as_ref() == Some(&record.id);
        let trust_switch = self.switch(
            Control::Trust(record.id.clone()),
            "Trust this device",
            trust,
            record.verified && enabled,
            w,
            cx,
        );
        let actions = row()
            .flex_wrap()
            .child(self.button(Control::Accept(record.id.clone()), "Accept", Primary, enabled, w, cx))
            .child(self.button(
                Control::Decline(record.id.clone()),
                "Decline",
                Secondary,
                enabled,
                w,
                cx,
            ));
        let trust_help = if record.verified {
            "Trust lets this device send without asking again. You can revoke it in Settings."
        } else {
            "This device did not prove its identity. You can accept this transfer once."
        };
        let heading = format!("Incoming transfer from {}", record.sender);
        let count = self.model.pending.len();
        Some(
            panel(p, w)
                .id("transfer-review")
                .role(Role::Group)
                .aria_label(heading.clone())
                .aria_value(format!(
                    "{details} · {} · {} · {trust_help}",
                    contents(&record),
                    record.fingerprint
                ))
                .flex_none()
                .border_color(rgb(p.accent))
                .child(
                    row()
                        .items_start()
                        .child(p.icon(Icon::ArrowDown, p.accent, 20.).flex_none())
                        .child(
                            section_header(heading, (!details.is_empty()).then_some(&details), p)
                                .min_w_0()
                                .flex_1(),
                        )
                        .when(count > 1, |d| d.child(badge(format!("1 of {count}"), p, false))),
                )
                .child(payload(&record, p))
                .child(fingerprint(&record.fingerprint, p))
                .child(stack().gap_1().child(trust_switch).child(caption(p, trust_help)))
                .child(actions),
        )
    }

    fn device(&mut self, peer: Peer, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let selected = self.model.selected_peer.as_ref() == Some(&peer.fingerprint);
        let details = description(&peer.model, &peer.device_type);
        let pin = short_fingerprint(&peer.fingerprint);
        let alias = if peer.alias.trim().is_empty() {
            "Unnamed device".to_owned()
        } else {
            peer.alias
        };
        let name = if self.model.peers.len() > 1 {
            format!("{alias} · {pin}")
        } else {
            alias.clone()
        };
        let control = Control::Select(peer.fingerprint);
        let focus = self.controls.handle(control.clone(), cx);
        let focused = focus.is_focused(w);
        let entity = cx.weak_entity();
        let item = row()
            .id(control_id(&control))
            .track_focus(&focus)
            .role(Role::RadioButton)
            .aria_label(name)
            .aria_toggled(selected.into())
            .aria_value(format!("{details} {pin}{}", if peer.trusted { " trusted" } else { "" }))
            .cursor_pointer()
            .hover(gpui::Styled::underline)
            .border_2()
            .rounded(px(10.))
            .border_color(rgb(if focused {
                p.focus
            } else if selected {
                p.accent
            } else {
                p.line
            }))
            .when(focused, gpui::Styled::border_dashed)
            .bg(rgb(if selected { p.canvas } else { p.surface }))
            .px_3()
            .py_2()
            .child(
                p.icon(
                    if selected { Icon::Check } else { Icon::Transfer },
                    if selected { p.accent } else { p.muted },
                    18.,
                )
                .flex_none(),
            )
            .child(
                stack()
                    .gap_1()
                    .flex_1()
                    .min_w_0()
                    .child(div().font_weight(p.interface.emphasis()).child(alias))
                    .child(
                        row()
                            .flex_wrap()
                            .when(!details.is_empty(), |d| d.child(caption(p, details)))
                            .child(caption(p, pin).font(p.mono.font())),
                    ),
            )
            .when(peer.trusted, |d| d.child(badge("Trusted", p, false)));
        scroll::target(
            bind_activate(item, true, move |w, cx| {
                let _ = entity.update(cx, |app, cx| app.execute(control.clone(), w, cx));
            }),
            focused,
        )
    }

    fn nearby(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let online = self.session.connected;
        let on = online && self.model.config.discoverable;
        let mut heading = row().justify_between().child(section_header("Nearby devices", None, p));
        if on {
            heading = heading.child(self.button(
                Control::Refresh,
                ButtonLabel::leading(Icon::Refresh, "Refresh"),
                Ghost,
                true,
                w,
                cx,
            ));
        } else if online {
            heading = heading.child(self.button(
                Control::Discoverable,
                "Turn on discovery",
                Secondary,
                !self.session.submitting,
                w,
                cx,
            ));
        }
        let mut content = panel(p, w).flex_none().child(heading);
        if self.model.peers.is_empty() {
            let (title, hint) = if !online {
                (
                    "Connecting to Transfer…",
                    "Nearby devices will appear when the service is available.",
                )
            } else if !on {
                (
                    "Discovery is off",
                    "Turn it on to find devices and let others on this network find you.",
                )
            } else {
                (
                    "Looking for devices",
                    "Open LocalSend or Transfer on another device connected to the same network.",
                )
            };
            return content.child(
                row()
                    .gap_3()
                    .py_2()
                    .child(
                        p.icon(if on { Icon::Wifi } else { Icon::WifiOff }, p.muted, 24.)
                            .flex_none(),
                    )
                    .child(
                        section_header(title, Some(hint), p)
                            .id("nearby-status")
                            .role(Role::Status)
                            .aria_label(title)
                            .aria_value(hint)
                            .min_w_0()
                            .flex_1(),
                    ),
            );
        }
        for peer in self.model.peers.clone() {
            content = content.child(self.device(peer, w, cx));
        }
        content
    }

    fn compose(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let enabled = !self.session.submitting;
        let mut content = panel(p, w)
            .flex_none()
            .child(section_header("What to send", None, p))
            .child(
                row()
                    .flex_wrap()
                    .child(self.button(
                        Control::PickFiles,
                        ButtonLabel::leading(Icon::File, "Choose files"),
                        Secondary,
                        enabled,
                        w,
                        cx,
                    ))
                    .child(self.button(
                        Control::PickFolders,
                        ButtonLabel::leading(Icon::Folder, "Choose folders"),
                        Secondary,
                        enabled,
                        w,
                        cx,
                    )),
            );
        for (index, path) in self.model.selected_paths.clone().iter().enumerate() {
            let label = path.to_str().unwrap_or("Unsupported file name");
            content = content.child(
                row().child(div().flex_1().min_w_0().child(label.to_owned())).child(
                    self.button(
                        Control::Remove(index),
                        ButtonLabel::icon(Icon::Close, format!("Remove {label}")),
                        Ghost,
                        enabled,
                        w,
                        cx,
                    )
                    .w(px(40.))
                    .px_0(),
                ),
            );
        }
        let valid = self.model.send_target();
        let hint = if !self.session.connected {
            "Waiting for the transfer service."
        } else {
            valid.err().unwrap_or("Ready to send")
        };
        content.child(field("Text or URL", &self.snippet, w, cx)).child(
            row()
                .justify_between()
                .child(
                    caption(p, hint)
                        .id("send-hint")
                        .role(Role::Status)
                        .aria_label(hint)
                        .flex_1()
                        .min_w_0(),
                )
                .child(self.button(
                    Control::Send,
                    ButtonLabel::leading(Icon::ArrowUp, "Send"),
                    Primary,
                    self.session.connected && enabled && valid.is_ok(),
                    w,
                    cx,
                )),
        )
    }

    fn progress(&mut self, index: usize, job: Progress, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let text = job.total.map_or_else(
            || size(job.received),
            |total| format!("{} of {}", size(job.received), size(total)),
        );
        let label = if job.sending { "Sending" } else { "Receiving" };
        let multiple = self.model.active.len() > 1;
        let name = numbered(label, index, self.model.active.len());
        let ratio = job
            .total
            .filter(|total| *total > 0)
            .map_or(0., |total| (job.received as f32 / total as f32).clamp(0., 1.));
        let progress = div()
            .id(SharedString::from(format!("progress-{}", job.id)))
            .role(Role::ProgressIndicator)
            .aria_label(name.clone())
            .aria_value(text.clone())
            .aria_numeric_value(job.received as f64)
            .aria_min_numeric_value(0.)
            .when_some(job.total, |d, total| d.aria_max_numeric_value(total as f64))
            .w_full()
            .h(px(8.))
            .rounded_full()
            .bg(rgb(p.line))
            .child(div().w(relative(ratio)).h_full().rounded_full().bg(rgb(p.accent)));
        panel(p, w)
            .flex_none()
            .child(
                row().child(section_header(label, Some(&text), p).flex_1()).child(
                    self.button(
                        Control::Cancel(job.id),
                        "Cancel",
                        Secondary,
                        !self.session.submitting,
                        w,
                        cx,
                    )
                    .when(multiple, |d| d.aria_label(format!("Cancel · {name}"))),
                ),
            )
            .child(progress)
    }

    fn receipt(&mut self, index: usize, record: TransferRecord, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let id = record.id.clone();
        let heading = format!("Received from {}", record.sender);
        let count = self.model.recent.len();
        let name = numbered(&heading, index, count);
        let mut action = |control, label: &'static str| {
            self.button(control, label, Secondary, true, w, cx)
                .when(count > 1, |d| d.aria_label(format!("{label} · {name}")))
        };
        let mut actions = row().flex_wrap();
        if let Some(text) = &record.text {
            actions = actions.child(action(Control::Copy(id.clone()), "Copy"));
            if model::is_http_url(text.trim()) {
                actions = actions.child(action(Control::Open(id.clone()), "Open"));
            }
        } else if !record.paths.is_empty() {
            actions = actions.child(action(Control::Open(id.clone()), "Open in Files"));
        }
        actions = actions.child(action(Control::AskAgent(id), "Ask Agent"));
        let when = timestamp(record.timestamp, crowbar_ui::time_format::current(cx));
        panel(p, w)
            .id(SharedString::from(format!("receipt-{}", record.id)))
            .role(Role::Group)
            .aria_label(name)
            .aria_value(format!("{when} · {}", contents(&record)))
            .flex_none()
            .child(section_header(heading, Some(&when), p))
            .child(payload(&record, p))
            .child(actions)
    }

    fn recent(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        if self.model.recent.is_empty() && self.model.outgoing.is_empty() {
            let title = "No recent transfers";
            let hint = "Files and text you receive will appear here.";
            return panel(p, w).flex_none().child(
                row()
                    .gap_3()
                    .child(p.icon(Icon::Clock, p.muted, 24.).flex_none())
                    .child(
                        section_header(title, Some(hint), p)
                            .id("empty-recent")
                            .role(Role::Status)
                            .aria_label(title)
                            .aria_value(hint),
                    ),
            );
        }
        let mut view = stack().gap_3();
        for (index, record) in self.model.recent.clone().into_iter().enumerate() {
            view = view.child(self.receipt(index, record, w, cx));
        }
        if !self.model.outgoing.is_empty() {
            view = view.child(section_header("Outgoing", None, p));
            for record in &self.model.outgoing {
                let result = match &record.outcome {
                    SendOutcome::Completed => format!("Sent to {}", record.alias),
                    SendOutcome::Cancelled => format!("Cancelled send to {}", record.alias),
                    SendOutcome::Failed { message } => format!("Could not send to {} · {message}", record.alias),
                };
                let when = timestamp(record.timestamp, crowbar_ui::time_format::current(cx));
                view = view.child(
                    panel(p, w)
                        .flex_none()
                        .id(SharedString::from(format!("outgoing-{}", record.id)))
                        .role(Role::Status)
                        .aria_label(result.clone())
                        .aria_value(when.clone())
                        .child(section_header(result, Some(&when), p)),
                );
            }
        }
        view
    }

    fn settings(&mut self, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.palette;
        let enabled = self.session.connected && !self.session.submitting;
        let settings = panel(p, w)
            .flex_none()
            .child(
                stack()
                    .gap_1()
                    .child(self.switch(
                        Control::Discoverable,
                        "Discoverable",
                        self.session.connected && self.model.config.discoverable,
                        enabled,
                        w,
                        cx,
                    ))
                    .child(caption(
                        p,
                        "Allow nearby devices to find this computer and request a transfer.",
                    )),
            )
            .child(divider(p))
            .child(field("Device display name", &self.alias, w, cx))
            .child(field("Download folder", &self.download_dir, w, cx))
            .child(row().justify_end().child(self.button(
                Control::SaveSettings,
                "Save settings",
                Primary,
                enabled,
                w,
                cx,
            )));
        let mut trusted = panel(p, w).flex_none().child(section_header(
            "Trusted devices",
            Some("These devices can send files and text without asking again."),
            p,
        ));
        if self.model.config.trusted_peers.is_empty() {
            let empty = "No trusted devices";
            trusted = trusted.child(
                caption(p, empty)
                    .id("empty-trusted")
                    .role(Role::Status)
                    .aria_label(empty),
            );
        }
        for peer in self.model.config.trusted_peers.clone() {
            let name = if peer.alias.is_empty() {
                "Unnamed device".to_owned()
            } else {
                peer.alias
            };
            let pin = short_fingerprint(&peer.fingerprint);
            let revoke = self
                .button(Control::Revoke(peer.fingerprint), "Revoke", Secondary, enabled, w, cx)
                .aria_label(format!("Revoke trust for {name}, {pin}"));
            trusted = trusted.child(
                row()
                    .child(section_header(name, Some(&pin), p).flex_1().min_w_0())
                    .child(revoke),
            );
        }
        stack().gap_3().child(settings).child(trusted)
    }
}

impl TransferApp {
    fn navigation(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let mut tabs = row()
            .id("transfer-pages")
            .role(Role::TabList)
            .aria_label("Transfer pages")
            .px_4()
            .py_2()
            .border_b_1()
            .border_color(rgb(p.line));
        for (page, icon, name) in [
            (Page::Send, Icon::Transfer, "Send"),
            (Page::Recent, Icon::Clock, "Recent"),
            (Page::Settings, Icon::Settings, "Settings"),
            (Page::Browser, Icon::Browser, "Browser Drop"),
        ] {
            let selected = self.model.page == page;
            let label = if w.viewport_size().width < px(600.) {
                ButtonLabel::from(name)
            } else {
                ButtonLabel::leading(icon, name)
            };
            let tab = self
                .button(
                    Control::Page(page),
                    label,
                    if selected { Primary } else { Ghost },
                    true,
                    w,
                    cx,
                )
                .role(Role::Tab)
                .aria_selected(selected)
                .px_3()
                .h(p.grow(34.));
            tabs = tabs.child(tab);
        }
        tabs
    }

    fn footer(&self, cx: &Context<Self>) -> Stateful<Div> {
        let p = self.palette;
        let status = if !self.session.connected {
            "Transfer service unavailable. Reconnecting…".to_owned()
        } else if let Some(message) = self.model.error.as_ref().or(self.model.notice.as_ref()) {
            message.clone()
        } else if self.model.config.discoverable {
            format!("Discoverable as {}", self.model.config.alias)
        } else {
            "Discovery is off".into()
        };
        row()
            .id("transfer-status")
            .role(Role::Status)
            .aria_label(status.clone())
            .border_t_1()
            .border_color(rgb(p.line))
            .px_4()
            .py_2()
            .text_size(p.interface.px(12.))
            .text_color(rgb(if self.model.error.is_some() { p.danger } else { p.muted }))
            .child(div().flex_1().min_w_0().child(status))
            .when(self.browser.read(cx).active(), |d| {
                d.child(badge("Browser Drop active", p, true))
            })
    }

    fn prune_handles(&mut self) {
        self.controls.retain(|control| match control {
            Control::Select(key) => self.model.peers.iter().any(|peer| &peer.fingerprint == key),
            Control::Revoke(key) => self
                .model
                .config
                .trusted_peers
                .iter()
                .any(|peer| &peer.fingerprint == key),
            Control::Copy(id) | Control::Open(id) | Control::AskAgent(id) => {
                self.model.recent.iter().any(|record| &record.id == id)
            }
            Control::Accept(id) | Control::Decline(id) | Control::Trust(id) => {
                self.model.pending.first().is_some_and(|record| &record.id == id)
            }
            Control::Cancel(id) => self.model.active.iter().any(|job| &job.id == id),
            Control::Remove(index) => *index < self.model.selected_paths.len(),
            _ => true,
        });
    }
}

impl Render for TransferApp {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        if std::mem::take(&mut self.reveal_review) {
            w.focus(&self.focus, cx);
            self.scroll.set_offset(Default::default());
        }
        self.prune_handles();
        let tabs = self.navigation(w, cx);
        let mut body = div()
            .flex_1()
            .min_h_0()
            .flex()
            .flex_col()
            .p_4()
            .gap_3()
            .when(w.viewport_size().height < px(600.), |d| d.p_3().gap_2());
        if let Some(review) = self.review(w, cx) {
            body = body.child(review);
        }
        for (index, job) in self.model.active.clone().into_iter().enumerate() {
            body = body.child(self.progress(index, job, w, cx));
        }
        body = match self.model.page {
            Page::Send => body.child(self.nearby(w, cx)).child(self.compose(w, cx)),
            Page::Recent => body.child(self.recent(w, cx)),
            Page::Settings => body.child(self.settings(w, cx)),
            Page::Browser => body.child(self.browser.clone()),
        };
        let body = scroll::follow(body, &self.scroll, w.last_input_was_keyboard(), Some(&self.focus))
            .id("transfer-body")
            .track_scroll(&self.scroll)
            .overflow_y_scroll();
        div()
            .id("transfer-root")
            .role(Role::Group)
            .aria_label("Transfer")
            .key_context("Transfer")
            .track_focus(&self.focus)
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(p.canvas))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(13.))
            .font(p.interface.font())
            .child(titlebar(
                "Transfer",
                window_controls(p, w, {
                    let entity = cx.weak_entity();
                    move |w, cx| {
                        let _ = entity.update(cx, |app, cx| app.execute(Control::Close, w, cx));
                    }
                })
                .focus(&self.window_controls_focus),
                p,
            ))
            .child(tabs)
            .child(body)
            .child(self.footer(cx))
            .on_action(|_: &Tab, w, cx| w.focus_next(cx))
            .on_action(|_: &BackTab, w, cx| w.focus_prev(cx))
            .on_key_down(cx.listener(|app, event, window, cx| {
                if scroll::page(&app.scroll, event) {
                    window.focus(&app.focus, cx);
                    cx.stop_propagation();
                    cx.notify();
                }
            }))
            .on_action(cx.listener(|app, _: &Refresh, w, cx| app.execute(Control::Refresh, w, cx)))
            .on_action(cx.listener(|app, _: &Pick, w, cx| app.execute(Control::PickFiles, w, cx)))
            .on_action(cx.listener(|app, _: &PickFolders, w, cx| app.execute(Control::PickFolders, w, cx)))
            .on_action(cx.listener(|app, _: &Send, w, cx| app.execute(Control::Send, w, cx)))
            .on_action(cx.listener(|app, _: &Compose, w, cx| app.execute(Control::Page(Page::Send), w, cx)))
            .on_action(cx.listener(|app, _: &Settings, w, cx| app.execute(Control::Page(Page::Settings), w, cx)))
            .on_action(cx.listener(|app, _: &Recent, w, cx| app.execute(Control::Page(Page::Recent), w, cx)))
            .on_action(cx.listener(|app, _: &BrowserDrop, w, cx| app.execute(Control::Page(Page::Browser), w, cx)))
            .on_action(cx.listener(|app, _: &Quit, w, cx| app.execute(Control::Close, w, cx)))
    }
}
