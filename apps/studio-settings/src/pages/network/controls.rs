use super::{
    NetworkPage,
    action::{Action, same_target},
    view,
};
use crate::Settings;
use crate::layout;
use crate::network::{security_label, signal_label, signal_quality};
use crate::pages::choices;
use crate::pages::common::{PageAction, device_button, reveal_group, tab_focus, toggled};
use crate::theme::Palette;
use crowbar_actions::network::{WifiNetwork, WifiState, WifiStation};
use crowbar_ui::{TEXT_BODY, TEXT_SUPPORTING, compact::search_field};
use gpui::{Context, Div, FocusHandle, Focusable, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(super) struct Row {
    network: WifiNetwork,
    trigger: FocusHandle,
    primary: FocusHandle,
    forget: FocusHandle,
}

impl Row {
    fn new(network: &WifiNetwork, cx: &mut Context<Settings>) -> Self {
        Self {
            network: network.clone(),
            trigger: tab_focus(cx),
            primary: tab_focus(cx),
            forget: tab_focus(cx),
        }
    }

    fn focused(&self, w: &Window) -> bool {
        self.trigger.is_focused(w) || self.primary.is_focused(w) || self.forget.is_focused(w)
    }
}

impl NetworkPage {
    pub(super) fn prepare_controls(&mut self, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        let station = self
            .state
            .async_state
            .value()
            .and_then(|snapshot| match &snapshot.wifi {
                WifiState::Available(st) if st.powered => Some(st),
                _ => None,
            });
        let adapter = station.map(|station| station.adapter.clone());
        let changed = adapter != self.adapter;
        let mut old = std::mem::take(&mut self.rows);
        if let Some(st) = station {
            for net in &st.networks {
                let row = if !changed && let Some(index) = old.iter().position(|r| r.network.name() == net.name()) {
                    let mut row = old.swap_remove(index);
                    if !same_target(&row.network, net) {
                        if row.focused(window) {
                            window.focus(&row.trigger, cx);
                        }
                        row.primary = tab_focus(cx);
                        row.forget = tab_focus(cx);
                    }
                    row.network.clone_from(net);
                    row
                } else {
                    Row::new(net, cx)
                };
                self.rows.push(row);
            }
        }
        if old.iter().any(|row| row.focused(window)) || (changed && self.scan_focus.is_focused(window)) {
            window.focus(fallback, cx);
        }
        if changed {
            self.scan_focus = tab_focus(cx);
            self.adapter = adapter;
        }
        if self
            .expanded
            .as_ref()
            .is_some_and(|focus| !self.rows.iter().any(|r| r.trigger == *focus))
        {
            self.expanded = None;
        }
        if let Some(prompt) = &self.state.wifi_prompt
            && (changed || !self.rows.iter().any(|row| same_target(&row.network, prompt)))
        {
            if self.passphrase_input.focus_handle(cx).is_focused(window)
                || self.show.is_focused(window)
                || self.cancel.is_focused(window)
                || self.submit.is_focused(window)
            {
                window.focus(fallback, cx);
            }
            self.clear_prompt(None, cx);
        }
    }

    pub(super) fn collapse(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        let Some(focus) = self.expanded.take() else {
            return false;
        };
        window.focus(&focus, cx);
        true
    }

    pub(super) fn wifi_station_card(
        &self,
        station: &WifiStation,
        p: Palette,
        w: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let section = view::section(p, w);
        if !station.powered {
            return section.child(view::wireless(station, p));
        }
        let enabled = !self.state.async_state.is_in_flight();
        let ui = Controls { p, w, cx, enabled };
        let mut section = section.child(
            div()
                .flex()
                .items_start()
                .gap_1()
                .min_w_0()
                .when(choices::stacked(w), gpui::Styled::flex_col)
                .child(
                    div()
                        .min_w_0()
                        .when(!choices::stacked(w), gpui::Styled::flex_1)
                        .child(view::wireless(station, p)),
                )
                .child(ui.scan(&self.scan_focus, station.scanning)),
        );
        if let Some(prompt) = &self.state.wifi_prompt {
            section = section.child(ui.form(self, &prompt.ssid));
        }
        if self.rows.is_empty() {
            if station.scanning {
                return section;
            }
            let message = "No networks found. Choose Scan to look again.";
            return section.child(
                div()
                    .id("no-networks")
                    .role(Role::Status)
                    .aria_label(message)
                    .text_size(p.interface.px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child(message),
            );
        }
        section.child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .gap(px(if layout::Layout::short(w) { 2. } else { 4. }))
                .children(
                    self.rows
                        .iter()
                        .map(|row| ui.network(row, self.expanded.as_ref() == Some(&row.trigger))),
                ),
        )
    }
}

struct Controls<'a> {
    p: Palette,
    w: &'a Window,
    cx: &'a Context<'a, Settings>,
    enabled: bool,
}

impl Controls<'_> {
    fn paired(&self) -> bool {
        self.w.viewport_size().width >= px(456.)
    }

    fn button(
        &self,
        focus: &FocusHandle,
        label: &'static str,
        primary: bool,
        enabled: bool,
        action: impl Fn(&mut Settings, &mut Window, &mut Context<Settings>) + 'static,
    ) -> Stateful<Div> {
        device_button(
            PageAction {
                id: focus.into(),
                focus,
                label: label.into(),
                p: self.p,
                primary,
                enabled: self.enabled && enabled,
            },
            self.w,
            self.cx,
            action,
        )
    }

    fn scan(&self, focus: &FocusHandle, scanning: bool) -> impl IntoElement {
        let scan = self.button(
            focus,
            if scanning { "Scanning…" } else { "Scan" },
            false,
            !scanning,
            move |this, _, cx| {
                this.pages.network.mutate_network(Action::Scan, cx);
            },
        );
        if !scanning {
            return scan.into_any_element();
        }
        let message = "Choose Refresh to see results.";
        let guidance = div()
            .debug_selector(|| "Scan guidance".into())
            .flex()
            .flex_col()
            .items_start()
            .gap_1()
            .min_w_0()
            .child(scan)
            .child(
                div()
                    .id("scan-guidance")
                    .role(Role::Status)
                    .aria_label(message)
                    .text_size(self.p.interface.px(TEXT_SUPPORTING))
                    .text_color(rgb(self.p.muted))
                    .child(message),
            );
        reveal_group(guidance, focus.is_focused(self.w), self.cx).into_any_element()
    }

    fn network(&self, row: &Row, open: bool) -> Div {
        let Self { p, w, cx, enabled } = *self;
        let net = &row.network;
        let state = if net.connected {
            "Current"
        } else if net.joining {
            "Connecting"
        } else if net.known {
            "Saved"
        } else {
            "Available"
        };
        let security = security_label(&net.security);
        let signal = signal_label(net);
        let details = format!("{state} · {security} · {signal}");
        let short = layout::Layout::short(self.w);
        let paired = self.paired();
        let caption = if short && open {
            format!("{state} · {security}")
        } else if choices::stacked(w) {
            match net.signal_dbm {
                Some(dbm) => format!("{state} · {security} · {}", signal_quality(dbm)),
                None => format!("{state} · {security}"),
            }
        } else {
            details.clone()
        };
        let status = caption.clone();
        let label = net.ssid.clone();
        let trigger = choices::control(&row.trigger, p, w, enabled)
            .role(Role::Button)
            .aria_label(net.ssid.clone())
            .aria_description(details)
            .aria_expanded(open)
            .line_height(p.interface.line(14.))
            .px(px(4.))
            .py(px(2.))
            .when(short, |row| {
                row.min_h(p.grow(30.)).line_height(p.interface.line(13.)).py_0()
            })
            .child(
                div()
                    .min_w_0()
                    .flex_1()
                    .flex()
                    .when(!paired, gpui::Styled::flex_col)
                    .when(paired, |d| d.items_center().gap_2())
                    .child(
                        div()
                            .debug_selector(move || label)
                            .when(paired, |d| d.flex_1().min_w_0())
                            .when(short, |name| {
                                name.font(p.mono.font()).text_size(p.mono.px(TEXT_SUPPORTING))
                            })
                            .font_weight(if short { p.mono } else { p.interface }.emphasis())
                            .child(net.ssid.clone()),
                    )
                    .child(
                        div()
                            .debug_selector(move || status)
                            .when(paired, gpui::Styled::flex_none)
                            .text_color(rgb(p.muted))
                            .text_size(p.interface.px(TEXT_SUPPORTING))
                            .child(caption),
                    ),
            )
            .child(layout::disclosure(p, open));
        let focus = row.trigger.clone();
        let trigger = choices::activate(trigger, enabled, cx, move |this, w, cx| {
            let page = &mut this.pages.network;
            if page.state.wifi_prompt.is_some() {
                page.clear_prompt(None, cx);
            }
            w.focus(&focus, cx);
            page.expanded = (!open).then(|| focus.clone());
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            cx.notify();
        });
        let group = div().flex().flex_col().gap(px(2.)).min_w_0().child(trigger);
        if !open {
            return group;
        }
        let mut actions = div()
            .debug_selector(|| "Network actions".into())
            .flex()
            .items_center()
            .gap_1()
            .min_w_0();
        let name = net.ssid.clone();
        if net.in_use() {
            let network = net.clone();
            actions = actions.child(
                self.button(&row.primary, "Disconnect", false, true, move |this, _, cx| {
                    this.pages
                        .network
                        .mutate_network(Action::Disconnect(network.clone()), cx);
                })
                .aria_label(format!("Disconnect {name}")),
            );
        } else {
            let network = net.clone();
            let needs_pass = net.needs_passphrase();
            actions = actions.child(
                self.button(&row.primary, "Connect", true, true, move |this, w, cx| {
                    let page = &mut this.pages.network;
                    if needs_pass {
                        page.expanded = None;
                        page.open_prompt(network.clone(), w, cx);
                    } else {
                        page.mutate_network(Action::Connect(network.clone(), None), cx);
                    }
                })
                .aria_label(format!("Connect to {}", net.ssid)),
            );
        }
        if net.known {
            let network = net.clone();
            actions = actions.child(
                self.button(&row.forget, "Forget", false, true, move |this, _, cx| {
                    this.pages.network.mutate_network(Action::Forget(network.clone()), cx);
                })
                .aria_label(format!("Forget {}", net.ssid)),
            );
        }
        reveal_group(group.child(actions), row.focused(w), cx)
    }

    fn form(&self, page: &NetworkPage, ssid: &str) -> Div {
        let Self { p, w, cx, .. } = *self;
        let input = page.passphrase_input.read(cx);
        let shown = !input.is_masked();
        let can_submit = page.state.can_submit_passphrase(input.is_empty(), input.is_composing());
        let typing = page.passphrase_input.focus_handle(cx).is_focused(w);
        let paired = self.paired();
        let short = layout::Layout::short(self.w) && !paired;
        let low = layout::Layout::height(w) < layout::Layout::PAGE_BAR + layout::Layout::ACTIONS + 71.;
        let fit = |button: Stateful<Div>| button.when(short && low, |b| b.h(p.grow(20.)));
        let field = search_field(&page.passphrase_input, None, p, w, cx)
            .flex_1()
            .h(p.grow(if !short {
                27.
            } else if low {
                21.
            } else {
                23.
            }))
            .pr_1()
            .map(|d| crate::scroll::target(d, typing));
        let show = self
            .button(
                &page.show,
                if shown { "Hide" } else { "Show" },
                false,
                true,
                move |this, _, cx| {
                    this.pages
                        .network
                        .passphrase_input
                        .update(cx, |input, cx| input.set_masked(shown, cx));
                },
            )
            .aria_label("Show passphrase")
            .aria_toggled(toggled(shown));
        let cancel = self.button(&page.cancel, "Cancel", false, true, |this, w, cx| {
            this.pages.network.clear_prompt(Some(w), cx);
        });
        let submit = self
            .button(&page.submit, "Connect", true, can_submit, |this, w, cx| {
                this.pages.network.submit_passphrase(Some(w), cx);
            })
            .aria_label(format!("Submit passphrase for {ssid}"));
        let title = format!("Connect to {ssid}");
        let heading = div()
            .text_size(p.interface.px(TEXT_BODY))
            .font_weight(p.interface.emphasis())
            .when(short, |d| {
                d.font(p.mono.font())
                    .text_size(p.mono.px(TEXT_SUPPORTING))
                    .line_height(p.mono.line(12.))
            })
            .child(if short { ssid.to_owned() } else { title.clone() });
        let focused = typing || page.show.is_focused(w) || page.cancel.is_focused(w) || page.submit.is_focused(w);
        let controls = div()
            .flex()
            .min_w_0()
            .when(paired, |d| d.items_center().gap_2())
            .when(!paired, |d| d.flex_col().gap(px(if short { 1. } else { 4. })))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .min_w_0()
                    .when(paired, gpui::Styled::flex_1)
                    .child(field)
                    .child(fit(show)),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .justify_end()
                    .child(fit(cancel))
                    .child(fit(submit)),
            );
        let form = div()
            .debug_selector(|| "Connection form".into())
            .max_w(p.grow(620.))
            .flex()
            .flex_col()
            .min_w_0()
            .gap(px(if short { 1. } else { 2. }))
            .child(heading)
            .child(controls);
        div().child(
            reveal_group(form, focused, cx)
                .id("wifi-connection-form")
                .role(Role::Group)
                .aria_label(title),
        )
    }
}
