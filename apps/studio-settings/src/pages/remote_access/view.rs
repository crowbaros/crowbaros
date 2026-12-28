// SPDX-License-Identifier: MIT

use super::{Change, DeviceRow, Pairing, RemoteAccessPage, Scopes, SettingsPage, qr};
use crate::{
    Settings,
    layout::{self, Layout},
    pages::{
        choices,
        common::{self, PageAction, reveal_group, tab_focus, toggled},
    },
    scroll,
    theme::Palette,
};
use chrono::{DateTime, Local};
use crowbar_actions::{
    text::printable,
    time_format::{TimeFormat, clock},
};
use crowbar_protocol::remote::{Scope, auth::Device};
use crowbar_ui::{TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, compact::search_field, time_format, toggle_pill};
use gpui::{Context, Div, FocusHandle, Focusable, Role, Stateful, Window, div, prelude::*, rgb};

fn seen(at: u64, format: TimeFormat) -> String {
    let Some(date) = i64::try_from(at)
        .ok()
        .and_then(|seconds| DateTime::from_timestamp(seconds, 0))
    else {
        return "Unknown".into();
    };
    let date = date.with_timezone(&Local);
    format!("{} · {}", date.format("%b %-d, %Y"), clock(format, &date))
}

fn permissions(scopes: Scopes) -> String {
    [
        (Scope::LeverRead, "Read threads"),
        (Scope::LeverOperate, "Operate Lever"),
        (Scope::LeverSecrets, "Answer secret requests"),
        (Scope::RemoteManage, "Manage devices"),
    ]
    .into_iter()
    .filter_map(|(scope, name)| scopes.contains(scope).then_some(name))
    .collect::<Vec<_>>()
    .join(" · ")
}

fn column() -> Div {
    div().flex().flex_col().min_w_0().gap_2()
}

fn line() -> Div {
    div().flex().flex_wrap().items_center().gap_2()
}

struct View<'a, 'b> {
    p: Palette,
    window: &'a Window,
    cx: &'a Context<'b, Settings>,
    enabled: bool,
}

impl View<'_, '_> {
    fn heading(&self, name: &'static str) -> Div {
        div()
            .text_size(self.p.interface.px(TEXT_SECTION))
            .font_weight(self.p.interface.emphasis())
            .child(name)
    }

    fn note(&self, text: impl Into<String>) -> Div {
        div()
            .min_w_0()
            .text_size(self.p.interface.px(TEXT_SUPPORTING))
            .text_color(rgb(self.p.muted))
            .child(text.into())
    }

    fn status(&self, id: &'static str, message: &str) -> Stateful<Div> {
        self.note(message)
            .id(id)
            .role(Role::Status)
            .aria_label(message.to_owned())
    }

    fn button(
        &self,
        focus: &FocusHandle,
        label: &'static str,
        primary: bool,
        act: impl Fn(&mut RemoteAccessPage, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        let handle = focus.clone();
        let spec = PageAction {
            id: focus.into(),
            focus,
            label: label.into(),
            p: self.p,
            primary,
            enabled: self.enabled,
        };
        common::page_action_button(spec, self.window, self.cx, move |this, window, cx| {
            window.focus(&handle, cx);
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            act(&mut this.pages.remote_access, window, cx);
            cx.notify();
        })
        .map(common::fresh_click)
        .flex_none()
        .whitespace_nowrap()
        .when(Layout::fit(self.window) == Layout::Compact, |b| {
            layout::small(self.p, b)
        })
        .map(|b| scroll::target(b, focus.is_focused(self.window)))
    }

    fn switch(
        &self,
        focus: &FocusHandle,
        label: &'static str,
        on: bool,
        description: &'static str,
        act: fn(&mut RemoteAccessPage, &mut Context<Settings>),
    ) -> Stateful<Div> {
        let row = choices::control(focus, self.p, self.window, self.enabled)
            .role(Role::Switch)
            .aria_label(label)
            .aria_description(description)
            .aria_toggled(toggled(on))
            .child(
                column()
                    .flex_1()
                    .gap_1()
                    .child(self.heading(label))
                    .child(self.note(description)),
            )
            .when(!Layout::tight(self.window), |row| {
                row.child(if on { "On" } else { "Off" })
            })
            .child(toggle_pill(on, self.p));
        let handle = focus.clone();
        choices::activate(row, self.enabled, self.cx, move |this, window, cx| {
            window.focus(&handle, cx);
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            act(&mut this.pages.remote_access, cx);
            cx.notify();
        })
    }

    fn configuration(&self, page: &RemoteAccessPage, status: &crowbar_protocol::remote::control::Status) -> Div {
        let on = status.enabled;
        let hint = if on {
            "Turn off to change the HTTPS port. Paired devices stay on the list."
        } else {
            "Allow paired devices on your Tailscale network to reach Lever."
        };
        let mut section = column().child(self.switch(&page.power, "Remote access", on, hint, RemoteAccessPage::toggle));
        if on && let Some(address) = &status.origin {
            section = section.child(
                self.status("remote-address", address)
                    .font(self.p.mono.font())
                    .text_color(rgb(self.p.text)),
            );
        }
        if let Some(message) = &status.diagnostic {
            section = section.child(self.status("remote-diagnostic", message));
        }
        if !on && status.origin.is_some() {
            section =
                section.child(
                    line().child(self.button(&page.cleanup, "Finish turning off", false, |page, _, cx| {
                        page.change(Change::Disable, cx);
                    })),
                );
        }
        let field = |input: &gpui::Entity<crowbar_ui::TextInput>| {
            let focused = input.focus_handle(self.cx).is_focused(self.window);
            search_field(input, None, self.p, self.window, self.cx)
                .pr_2()
                .map(|d| scroll::target(d, focused))
        };
        let layout = Layout::fit(self.window);
        let width = f32::from(self.window.viewport_size().width)
            - layout.sidebar(self.p.text_size())
            - 2. * layout.inset(self.window);
        let small = width < f32::from(self.p.grow(340.));
        let fields = div()
            .flex()
            .items_end()
            .gap_3()
            .when(small, |d| d.flex_col().items_start())
            .when(!on, |fields| {
                fields.child(
                    column()
                        .w(self.p.grow(108.))
                        .flex_none()
                        .child(self.heading("HTTPS port"))
                        .child(field(&page.port)),
                )
            })
            .child(
                column()
                    .when(small, gpui::Styled::w_full)
                    .when(!small, gpui::Styled::flex_1)
                    .child(self.heading("Machine name"))
                    .child(field(&page.name)),
            )
            .child(
                self.button(&page.save, "Save name", false, |page, _, cx| page.save_name(cx))
                    .h(self.p.grow(34.)),
            );
        let focused = page.name.focus_handle(self.cx).is_focused(self.window)
            || page.port.focus_handle(self.cx).is_focused(self.window)
            || page.save.is_focused(self.window);
        section.child(reveal_group(fields, focused, self.cx))
    }

    fn offer(&self, page: &RemoteAccessPage) -> Div {
        let description = if page.read_only {
            "This device can only read Lever threads."
        } else {
            "This device can read and operate Lever threads and answer secret requests."
        };
        column()
            .child(
                self.switch(&page.scope, "Read only", page.read_only, description, |page, _| {
                    page.read_only = !page.read_only;
                }),
            )
            .child(
                line().child(self.button(&page.pair, "Pair device", true, |page, _, cx| {
                    let scopes = if page.read_only {
                        Scopes::READ_ONLY
                    } else {
                        Scopes::PAIRING
                    };
                    page.change(Change::Pair(scopes), cx);
                })),
            )
    }

    fn pairing(&self, page: &RemoteAccessPage, pairing: &Pairing) -> Div {
        let controls = line()
            .child(self.button(&page.copy_link, "Copy link", false, |page, _, cx| page.copy(true, cx)))
            .child(self.button(&page.copy_code, "Copy code", false, |page, _, cx| page.copy(false, cx)))
            .child(self.button(&page.dismiss, "Dismiss", false, |page, window, cx| {
                page.pairing = None;
                page.state.status.clear();
                window.focus(&page.pair, cx);
            }));
        let title = if pairing.image.is_some() {
            "Scan to pair"
        } else {
            "Copy the link to pair"
        };
        let instructions = column()
            .child(self.heading(title))
            .child(self.note(permissions(pairing.grant.scopes)))
            .child(self.note("Keep this code private. It works once and expires in 5 minutes."));
        let image = pairing.image.as_ref().map(qr::render);
        let focused = page.copy_focused(self.window);
        if self.window.viewport_size().width < self.p.grow(680.) {
            let group = column().children(image).child(controls);
            return instructions.child(reveal_group(group, focused, self.cx));
        }
        let group = div()
            .flex()
            .gap_4()
            .children(image)
            .child(instructions.flex_1().child(controls));
        reveal_group(group, focused, self.cx)
    }

    fn device(&self, page: &RemoteAccessPage, row: &DeviceRow, device: &Device) -> Div {
        let id = row.id.clone();
        let name = printable(&device.device_name);
        let confirming = page.confirming.as_ref() == Some(&id);
        let scopes = permissions(device.scopes);
        let last_seen = format!("Last seen {}", seen(device.last_used_at, time_format::current(self.cx)));
        let identifier = format!("Device ID {}", printable(&id));
        let details = format!("{scopes}. {last_seen}. {identifier}");
        let mut info = column()
            .id(format!("remote-device-{id}"))
            .gap_1()
            .child(
                common::device_name(name.clone(), self.p)
                    .role(Role::Label)
                    .aria_label(name.clone())
                    .font_weight(self.p.interface.emphasis()),
            )
            .child(self.note(scopes))
            .child(self.note(last_seen))
            .child(
                self.note(identifier)
                    .font(self.p.mono.font())
                    .text_size(self.p.mono.px(TEXT_TECHNICAL)),
            );
        let actions = if confirming {
            info = info.child(self.note(format!("Disconnect {name}? You’ll need to pair it again.")));
            line()
                .child(self.button(&page.cancel, "Cancel", false, |page, w, cx| {
                    page.cancel_escape(w, cx);
                }))
                .child(self.button(&page.confirm, "Confirm revoke", false, move |page, _, cx| {
                    page.change(Change::Revoke(id.clone()), cx);
                }))
        } else {
            line().child(
                self.button(&row.focus, "Revoke", false, move |page, window, cx| {
                    page.confirming = Some(id.clone());
                    window.focus(&page.cancel, cx);
                })
                .aria_label(format!("Revoke {name}"))
                .aria_description(details),
            )
        };
        let stacked = confirming || self.window.viewport_size().width < self.p.grow(540.);
        let group = div()
            .flex()
            .gap_2()
            .when(stacked, |d| d.flex_col().items_start())
            .when(!stacked, gpui::Styled::items_center)
            .child(
                info.when(!stacked, gpui::Styled::flex_1)
                    .when(stacked, gpui::Styled::w_full),
            )
            .child(actions);
        reveal_group(
            group,
            row.focus.is_focused(self.window) || confirming && page.confirm_focused(self.window),
            self.cx,
        )
    }
}

impl RemoteAccessPage {
    fn copy_focused(&self, window: &Window) -> bool {
        [&self.copy_link, &self.copy_code, &self.dismiss]
            .iter()
            .any(|focus| focus.is_focused(window))
    }

    fn confirm_focused(&self, window: &Window) -> bool {
        self.cancel.is_focused(window) || self.confirm.is_focused(window)
    }

    pub(super) fn prepare(
        &mut self,
        p: Palette,
        window: &mut Window,
        fallback: &FocusHandle,
        cx: &mut Context<Settings>,
    ) {
        for input in [&self.name, &self.port] {
            input.update(cx, |input, _| {
                input.set_palette(p);
                input.set_disabled(self.state.is_in_flight());
            });
        }
        let Some(snapshot) = self.state.value() else {
            if self.content_focus.contains_focused(window, cx) {
                window.focus(fallback, cx);
            }
            self.rows.clear();
            self.confirming = None;
            return;
        };
        let devices = snapshot
            .devices
            .as_ref()
            .map_or(&[][..], |data| data.devices.as_slice());
        if !self.rows.iter().map(|r| &r.id).eq(devices.iter().map(|d| &d.device_id)) {
            if self.rows.iter().any(|r| r.focus.is_focused(window)) || self.confirm_focused(window) {
                window.focus(fallback, cx);
            }
            self.confirming = None;
            self.rows = devices
                .iter()
                .map(|d| DeviceRow {
                    id: d.device_id.clone(),
                    focus: tab_focus(cx),
                })
                .collect();
        }
        let on = snapshot.status.enabled;
        let offer_focused = self.pair.is_focused(window) || self.scope.is_focused(window);
        if self.pairing.is_some() && offer_focused {
            window.focus(&self.copy_link, cx);
        } else if self.pairing.is_none() && self.copy_focused(window) {
            window.focus(if on { &self.pair } else { &self.power }, cx);
        } else if (!on && offer_focused)
            || (on && self.port.focus_handle(cx).is_focused(window))
            || ((on || snapshot.status.origin.is_none()) && self.cleanup.is_focused(window))
        {
            window.focus(&self.power, cx);
        } else if self.confirming.is_none() && self.confirm_focused(window) {
            window.focus(fallback, cx);
        }
    }

    pub(super) fn content(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let view = View {
            p,
            window,
            cx,
            enabled: self.state.can_refresh(),
        };
        let page = column()
            .track_focus(&self.content_focus)
            .gap_5()
            .children(common::page_header(
                "Remote Access",
                "Use Lever from another device over Tailscale.",
                None,
                p,
                window,
            ));
        let Some(snapshot) = self.state.value() else {
            let message = if self.state.is_loading() {
                "Checking remote access…"
            } else {
                "Choose Refresh to try again."
            };
            return page.child(common::message_card(p, message));
        };
        let mut page = page.child(view.configuration(self, &snapshot.status));
        if snapshot.status.enabled {
            page = page.child(match &self.pairing {
                Some(pairing) => view.pairing(self, pairing),
                None => view.offer(self),
            });
        }
        let mut devices = column().gap_3().child(view.heading("Paired devices"));
        devices = match &snapshot.devices {
            Err(error) => devices.child(view.status("remote-devices-error", error)),
            Ok(data) if data.devices.is_empty() => devices.child(view.note("No paired devices.")),
            Ok(data) => devices.children(
                self.rows
                    .iter()
                    .zip(&data.devices)
                    .map(|(row, device)| view.device(self, row, device)),
            ),
        };
        page.child(devices)
    }
}
