// SPDX-License-Identifier: MIT
//! Network page: wired Ethernet inspection and Wi-Fi management via `NetworkBackend`
//! and the shared masked `crowbar_ui::TextInput`.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::network::{LinkState, NetworkBackend, NetworkError, NetworkSnapshot, WifiNetwork, WifiState, WifiStation};
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_button, page_header, tab_focus, toggled, unavailable_card};
use crate::theme::Palette;
use crowbar_ui::{
    FONT_MONO, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, TextInput, TextInputEvent,
    action_chip, badge, card, divider, section_header,
};
use gpui::{Context, Div, Entity, FocusHandle, Focusable, FontWeight, Subscription, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

pub(crate) const MAX_WIFI_PASSPHRASE: usize = 63;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WifiPrompt {
    pub(crate) network_path: String,
    pub(crate) ssid: String,
}

/// Pure, GPUI-independent state machine for the Network page.
pub(crate) struct NetworkState {
    pub(crate) async_state: AsyncState<NetworkSnapshot>,
    pub(crate) wifi_prompt: Option<WifiPrompt>,
}

impl NetworkState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            wifi_prompt: None,
        }
    }

    pub(crate) fn open_prompt(&mut self, network_path: String, ssid: String) -> bool {
        if self.async_state.is_in_flight() {
            return false;
        }
        self.wifi_prompt = Some(WifiPrompt { network_path, ssid });
        self.async_state.error = None;
        true
    }

    pub(crate) fn clear_prompt(&mut self) -> bool {
        self.wifi_prompt.take().is_some()
    }

    pub(crate) fn can_submit_passphrase(&self, is_empty: bool, is_composing: bool) -> bool {
        self.wifi_prompt.is_some() && !self.async_state.is_in_flight() && !is_empty && !is_composing
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, snapshot: NetworkSnapshot) {
        self.async_state.finish_ready(snapshot);
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        self.async_state.begin_mutation(pending_status)
    }

    pub(crate) fn finish_mutation(
        &mut self,
        result: Result<NetworkSnapshot, NetworkError>,
        done_status: impl Into<String>,
        fail_status: impl Into<String>,
    ) -> Result<(), String> {
        match result {
            Ok(snapshot) => {
                self.async_state.finish_mutation_ok(snapshot, done_status);
                Ok(())
            }
            Err(err) => {
                let msg = err.message().to_string();
                self.async_state.finish_mutation_err(msg.clone(), fail_status);
                Err(msg)
            }
        }
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Reading network interfaces…".into()
        } else if let Some(net) = self.async_state.value() {
            match &net.wifi {
                WifiState::Available(st) if st.connected_ssid.is_some() => {
                    format!("Wi-Fi connected · {}", st.connected_ssid.as_deref().unwrap_or(""))
                }
                WifiState::Available(_) => {
                    if net.ethernet.iter().any(|e| e.state == LinkState::Up) {
                        "Ethernet connected · Wi-Fi ready".into()
                    } else {
                        "Wi-Fi ready".into()
                    }
                }
                WifiState::Unavailable(_) => {
                    if net.ethernet.iter().any(|e| e.state == LinkState::Up) {
                        "Ethernet connected · No Wi-Fi adapter".into()
                    } else {
                        "No active network connection".into()
                    }
                }
            }
        } else {
            "Network ready".into()
        }
    }
}

struct NetworkMutation {
    pending_status: String,
    done_status: String,
    fail_status: &'static str,
    ok_event: &'static str,
    fail_event: &'static str,
}

pub(crate) struct NetworkPage {
    pub(crate) state: NetworkState,
    backend: Arc<dyn NetworkBackend>,
    scan_focus: FocusHandle,
    passphrase_input: Entity<TextInput>,
    _passphrase_sub: Subscription,
}

fn run_network_mutation(
    backend: &dyn NetworkBackend,
    action: impl FnOnce(&dyn NetworkBackend) -> Result<(), NetworkError>,
) -> Result<NetworkSnapshot, NetworkError> {
    action(backend)?;
    Ok(backend.fetch())
}

impl NetworkPage {
    pub(crate) fn new(backend: Arc<dyn NetworkBackend>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let passphrase_input = cx.new(|cx| {
            TextInput::new_masked("Type passphrase…", MAX_WIFI_PASSPHRASE, cx).with_aria_label("Wi-Fi passphrase")
        });
        let passphrase_sub = cx.subscribe_in(
            &passphrase_input,
            window,
            |this: &mut Settings, _, event, window, cx| {
                this.pages.network.handle_passphrase_event(*event, window, cx);
            },
        );
        Self {
            state: NetworkState::new(),
            backend,
            scan_focus: tab_focus(cx),
            passphrase_input,
            _passphrase_sub: passphrase_sub,
        }
    }

    /// Updates palette and disabled state without calling `cx.notify()` on idle renders.
    fn sync_input(&self, palette: Palette, cx: &mut Context<Settings>) {
        let disabled = self.state.async_state.is_in_flight();
        self.passphrase_input.update(cx, |input, _| {
            input.set_palette(palette);
            input.set_disabled(disabled);
        });
    }

    fn handle_passphrase_event(&mut self, event: TextInputEvent, window: &mut Window, cx: &mut Context<Settings>) {
        match event {
            TextInputEvent::Changed => {
                cx.notify();
            }
            TextInputEvent::Submit => {
                self.submit_passphrase(Some(window), cx);
            }
            TextInputEvent::Cancel => {
                if self.clear_prompt(Some(window), cx) {
                    cx.notify();
                }
            }
        }
    }

    fn clear_prompt(&mut self, window: Option<&mut Window>, cx: &mut Context<Settings>) -> bool {
        let had_prompt = self.state.clear_prompt();
        self.passphrase_input.update(cx, |input, cx| {
            input.clear(cx);
            input.set_masked(true, cx);
        });
        if had_prompt && let Some(window) = window {
            window.focus(&self.scan_focus, cx);
        }
        had_prompt
    }

    fn open_prompt(&mut self, network_path: String, ssid: String, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.open_prompt(network_path, ssid) {
            return;
        }
        self.passphrase_input.update(cx, |input, cx| {
            input.clear(cx);
            input.set_masked(true, cx);
        });
        let handle = self.passphrase_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn submit_passphrase(&mut self, window: Option<&mut Window>, cx: &mut Context<Settings>) {
        let input = self.passphrase_input.read(cx);
        if !self.state.can_submit_passphrase(input.is_empty(), input.is_composing()) {
            return;
        }
        let Some(prompt) = self.state.wifi_prompt.clone() else {
            return;
        };
        let secret = self.passphrase_input.update(cx, crowbar_ui::TextInput::take_text);
        self.connect_wifi_network(prompt.network_path, prompt.ssid, Some(secret), window, cx);
    }

    fn mutate_network(
        &mut self,
        meta: NetworkMutation,
        action: impl FnOnce(&dyn NetworkBackend) -> Result<(), NetworkError> + Send + 'static,
        cx: &mut Context<Settings>,
    ) {
        if !self.state.begin_mutation(meta.pending_status) {
            return;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { run_network_mutation(backend.as_ref(), action) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this
                    .pages
                    .network
                    .state
                    .finish_mutation(result, meta.done_status, meta.fail_status)
                {
                    Ok(()) => log::info!("STUDIO event={}", meta.ok_event),
                    Err(msg) => log::warn!("STUDIO event={} {msg}", meta.fail_event),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn trigger_wifi_scan(&mut self, device_path: String, cx: &mut Context<Settings>) {
        self.mutate_network(
            NetworkMutation {
                pending_status: "Scanning for Wi-Fi networks…".into(),
                done_status: "Wi-Fi scan updated.".into(),
                fail_status: "Wi-Fi scan failed.",
                ok_event: "wifi-scanned",
                fail_event: "wifi-scan-failed",
            },
            move |backend| backend.scan(&device_path),
            cx,
        );
    }

    fn connect_wifi_network(
        &mut self,
        network_path: String,
        ssid: String,
        passphrase: Option<String>,
        window: Option<&mut Window>,
        cx: &mut Context<Settings>,
    ) {
        if self.state.async_state.is_in_flight() {
            return;
        }
        self.clear_prompt(window, cx);
        self.mutate_network(
            NetworkMutation {
                pending_status: format!("Connecting to {ssid}…"),
                done_status: format!("Connected to {ssid}."),
                fail_status: "Wi-Fi connection failed.",
                ok_event: "wifi-connected",
                fail_event: "wifi-connect-failed",
            },
            move |backend| backend.connect(&network_path, passphrase),
            cx,
        );
    }

    fn disconnect_wifi_station(&mut self, device_path: String, cx: &mut Context<Settings>) {
        self.mutate_network(
            NetworkMutation {
                pending_status: "Disconnecting Wi-Fi…".into(),
                done_status: "Wi-Fi disconnected.".into(),
                fail_status: "Could not disconnect Wi-Fi.",
                ok_event: "wifi-disconnected",
                fail_event: "wifi-disconnect-failed",
            },
            move |backend| backend.disconnect(&device_path),
            cx,
        );
    }

    fn forget_wifi_network(&mut self, known_path: String, ssid: String, cx: &mut Context<Settings>) {
        self.mutate_network(
            NetworkMutation {
                pending_status: format!("Forgetting {ssid}…"),
                done_status: format!("Forgot {ssid}."),
                fail_status: "Could not forget network.",
                ok_event: "wifi-forgotten",
                fail_event: "wifi-forget-failed",
            },
            move |backend| backend.forget(&known_path),
            cx,
        );
    }

    fn wifi_station_card(&self, station: &WifiStation, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let dev_path_scan = station.device_path.clone();
        let dev_path_disc = station.device_path.clone();
        let is_connected = station.connected_ssid.is_some();
        let busy = self.state.async_state.busy;
        let state_badge = if station.scanning {
            "Scanning"
        } else if is_connected {
            "Connected"
        } else if station.powered {
            "Disconnected"
        } else {
            "Off"
        };
        let scan_focus_click = self.scan_focus.clone();

        let mut wifi_card = card(p).child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap_3()
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(
                                    div()
                                        .text_size(px(TEXT_SECTION))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child("Wi-Fi"),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(TEXT_TECHNICAL))
                                        .text_color(rgb(p.muted))
                                        .child(station.device_name.clone()),
                                )
                                .child(badge(state_badge, p, is_connected)),
                        )
                        .child(div().text_size(px(TEXT_SUPPORTING)).text_color(rgb(p.muted)).child(
                            if let Some(ssid) = &station.connected_ssid {
                                if station.addresses.is_empty() {
                                    format!("Connected to {ssid}")
                                } else {
                                    format!("Connected to {ssid} · {}", station.addresses.join(", "))
                                }
                            } else {
                                "Choose a network below or scan to discover nearby access points.".into()
                            },
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .when(is_connected, |d| {
                            d.child(
                                action_chip("wifi-disconnect-top", "Disconnect", p, false)
                                    .aria_label("Disconnect Wi-Fi")
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.pages.network.disconnect_wifi_station(dev_path_disc.clone(), cx);
                                    })),
                            )
                        })
                        .child(
                            page_button(
                                "wifi-scan",
                                &self.scan_focus,
                                if station.scanning || busy {
                                    "Scanning…"
                                } else {
                                    "Scan"
                                },
                                p,
                                window,
                                false,
                                !busy && station.powered,
                            )
                            .h(px(32.))
                            .px_3()
                            .on_click(cx.listener(move |this, _, w, cx| {
                                w.focus(&scan_focus_click, cx);
                                this.pages.network.trigger_wifi_scan(dev_path_scan.clone(), cx);
                            })),
                        ),
                ),
        );

        if let Some(prompt) = &self.state.wifi_prompt {
            let input_read = self.passphrase_input.read(cx);
            let show_passphrase = !input_read.is_masked();
            let can_submit = self
                .state
                .can_submit_passphrase(input_read.is_empty(), input_read.is_composing());
            wifi_card = wifi_card.child(
                div()
                    .p_4()
                    .rounded(px(10.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.accent))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(section_header(
                        format!("Connect to {}", prompt.ssid),
                        Some("Enter the WPA2/WPA3 passphrase. Passphrases are never logged."),
                        p,
                    ))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(crate::scroll::target(
                                div().flex_1().child(self.passphrase_input.clone()),
                                self.passphrase_input.focus_handle(cx).is_focused(window),
                            ))
                            .child(
                                action_chip(
                                    "wifi-passphrase-reveal",
                                    if show_passphrase { "Hide" } else { "Show" },
                                    p,
                                    show_passphrase,
                                )
                                .aria_label("Show passphrase")
                                .aria_toggled(toggled(show_passphrase))
                                .on_click(cx.listener(|this, _, w, cx| {
                                    let handle = this.pages.network.passphrase_input.update(cx, |input, cx| {
                                        let next_masked = !input.is_masked();
                                        input.set_masked(next_masked, cx);
                                        input.focus_handle(cx)
                                    });
                                    w.focus(&handle, cx);
                                    cx.notify();
                                })),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_end()
                            .gap_2()
                            .child(
                                action_chip("wifi-prompt-cancel", "Cancel", p, false).on_click(cx.listener(
                                    |this, _, w, cx| {
                                        this.navigation.reveal = this.pages.network.clear_prompt(Some(w), cx);
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(
                                action_chip("wifi-prompt-submit", "Connect", p, can_submit)
                                    .aria_label(format!("Submit passphrase for {}", prompt.ssid))
                                    .aria_disabled(!can_submit)
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        this.navigation.reveal = can_submit;
                                        this.pages.network.submit_passphrase(Some(w), cx);
                                    })),
                            ),
                    ),
            );
        }

        if station.networks.is_empty() {
            wifi_card = wifi_card.child(divider(p)).child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("No nearby Wi-Fi networks reported yet. Click Scan to search."),
            );
        } else {
            let mut list = div().flex().flex_col();
            for (i, net) in station.networks.iter().enumerate() {
                list = list
                    .child(divider(p))
                    .child(self.wifi_network_row(i, net, &station.device_path, p, cx));
            }
            wifi_card = wifi_card.child(list);
        }

        wifi_card
    }

    fn wifi_network_row(
        &self,
        index: usize,
        net: &WifiNetwork,
        device_path: &str,
        p: Palette,
        cx: &Context<Settings>,
    ) -> Div {
        let net_path = net.path.clone();
        let ssid = net.ssid.clone();
        let needs_pass = net.security.needs_passphrase() && !net.known;
        let known_path = net.known_network_path.clone();
        let ssid_forget = net.ssid.clone();
        let dev_path = device_path.to_string();

        div()
            .py_3()
            .flex()
            .items_center()
            .justify_between()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w(px(0.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(TEXT_LABEL))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .child(net.ssid.clone()),
                            )
                            .child(badge(net.security.label(), p, false))
                            .when(net.connected, |d| d.child(badge("Connected", p, true)))
                            .when(!net.connected && net.known, |d| d.child(badge("Saved", p, false))),
                    )
                    .child(
                        div()
                            .font_family(FONT_MONO)
                            .text_size(px(TEXT_TECHNICAL))
                            .text_color(rgb(p.muted))
                            .child(net.signal_label()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when_some(known_path, |d, kp| {
                        d.child(
                            action_chip(("wifi-forget", index), "Forget", p, false)
                                .aria_label(format!("Forget {}", net.ssid))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.pages
                                        .network
                                        .forget_wifi_network(kp.clone(), ssid_forget.clone(), cx);
                                })),
                        )
                    })
                    .child(if net.connected {
                        action_chip(("wifi-disconnect", index), "Disconnect", p, false)
                            .aria_label(format!("Disconnect {}", net.ssid))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.pages.network.disconnect_wifi_station(dev_path.clone(), cx);
                            }))
                    } else {
                        action_chip(("wifi-connect", index), "Connect", p, true)
                            .aria_label(format!("Connect to {}", net.ssid))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if this.pages.network.state.async_state.is_in_flight() {
                                    return;
                                }
                                this.navigation.reveal = needs_pass || this.pages.network.state.wifi_prompt.is_some();
                                if needs_pass {
                                    this.pages
                                        .network
                                        .open_prompt(net_path.clone(), ssid.clone(), window, cx);
                                } else {
                                    this.pages.network.connect_wifi_network(
                                        net_path.clone(),
                                        ssid.clone(),
                                        None,
                                        Some(window),
                                        cx,
                                    );
                                }
                            }))
                    }),
            )
    }
}

impl SettingsPage for NetworkPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.clear_prompt(None, cx);
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, refresh: &FocusHandle, cx: &mut Context<Settings>) {
        let wifi = self.state.async_state.value().map(|snapshot| &snapshot.wifi);
        if !matches!(wifi, Some(WifiState::Available(_))) {
            if self.scan_focus.is_focused(window) || self.passphrase_input.focus_handle(cx).is_focused(window) {
                window.focus(refresh, cx);
            }
            if self.state.wifi_prompt.is_some() {
                self.clear_prompt(None, cx);
            }
        }
        self.sync_input(p, cx);
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx.background_executor().spawn(async move { backend.fetch() });
        cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            let _ = this.update(cx, |this, cx| {
                let wifi_label = match &snapshot.wifi {
                    WifiState::Available(_) => "available",
                    WifiState::Unavailable(_) => "unavailable",
                };
                log::info!(
                    "STUDIO event=network-loaded ethernet={} wifi={wifi_label}",
                    snapshot.ethernet.len()
                );
                this.pages.network.state.finish_refresh(snapshot);
                cx.notify();
            });
        })
        .detach();
        true
    }

    fn can_refresh(&self) -> bool {
        self.state.async_state.can_refresh()
    }

    fn footer_status(&self) -> String {
        self.state.footer_status()
    }

    fn error(&self) -> Option<String> {
        self.state.async_state.error().map(str::to_string)
    }

    fn cancel_escape(&mut self, window: &mut Window, cx: &mut Context<Settings>) -> bool {
        if self.clear_prompt(Some(window), cx) {
            cx.notify();
            true
        } else {
            false
        }
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let mut page = div().flex().flex_col().gap_5().children(page_header(
            "Network",
            "Wired Ethernet and Wi-Fi connections through iwd.",
            None,
            p,
            window,
        ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Reading network interfaces…"));
        }

        let Some(snapshot) = self.state.async_state.value() else {
            return page.child(message_card(p, "Network state has not loaded yet."));
        };

        let mut eth_card = card(p).child(section_header(
            "Ethernet",
            Some("Wired network adapters and active IP addresses."),
            p,
        ));
        if snapshot.ethernet.is_empty() {
            eth_card = eth_card.child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child("No wired Ethernet adapter detected."),
            );
        } else {
            for (i, iface) in snapshot.ethernet.iter().enumerate() {
                let connected = iface.state == LinkState::Up;
                let addr_text = if iface.addresses.is_empty() {
                    if connected {
                        "Waiting for IP address".to_string()
                    } else {
                        "Cable unplugged".to_string()
                    }
                } else {
                    iface.addresses.join("  ·  ")
                };
                if i > 0 {
                    eth_card = eth_card.child(divider(p));
                }
                eth_card = eth_card.child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .py_1()
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .gap_1()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap_2()
                                        .child(
                                            div()
                                                .text_size(px(TEXT_SECTION))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .child(iface.name.clone()),
                                        )
                                        .when_some(iface.mac.clone(), |d, mac| {
                                            d.child(
                                                div()
                                                    .font_family(FONT_MONO)
                                                    .text_size(px(TEXT_TECHNICAL))
                                                    .text_color(rgb(p.muted))
                                                    .child(mac),
                                            )
                                        }),
                                )
                                .child(
                                    div()
                                        .font_family(FONT_MONO)
                                        .text_size(px(TEXT_SUPPORTING))
                                        .text_color(rgb(if connected { p.text } else { p.muted }))
                                        .child(addr_text),
                                ),
                        )
                        .child(badge(iface.state.label(), p, connected)),
                );
            }
        }
        page = page.child(eth_card);

        match &snapshot.wifi {
            WifiState::Unavailable(reason) => {
                page = page.child(unavailable_card(
                    "Wi-Fi unavailable",
                    reason,
                    "Wired Ethernet remains available. Connect a supported Wi-Fi adapter to manage wireless networks here.",
                    p,
                ));
            }
            WifiState::Available(station) => {
                page = page.child(self.wifi_station_card(station, p, window, cx));
            }
        }

        page
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{EthernetInterface, WifiSecurity};
    use std::sync::Mutex;

    struct FakeNetworkBackend {
        snapshot: Mutex<NetworkSnapshot>,
        fail_connect: bool,
    }

    impl NetworkBackend for FakeNetworkBackend {
        fn fetch(&self) -> NetworkSnapshot {
            self.snapshot.lock().unwrap().clone()
        }

        fn scan(&self, _: &str) -> Result<(), NetworkError> {
            Ok(())
        }

        fn connect(&self, _: &str, passphrase: Option<String>) -> Result<(), NetworkError> {
            if self.fail_connect || passphrase.as_deref() == Some("wrong") {
                return Err(NetworkError::Failed("Check the passphrase".into()));
            }
            let mut snap = self.snapshot.lock().unwrap();
            if let WifiState::Available(st) = &mut snap.wifi {
                st.connected_ssid = Some("StudioNet".into());
            }
            Ok(())
        }

        fn disconnect(&self, _: &str) -> Result<(), NetworkError> {
            let mut snap = self.snapshot.lock().unwrap();
            if let WifiState::Available(st) = &mut snap.wifi {
                st.connected_ssid = None;
            }
            Ok(())
        }

        fn forget(&self, _: &str) -> Result<(), NetworkError> {
            Ok(())
        }
    }

    fn sample_snapshot(connected: Option<&str>) -> NetworkSnapshot {
        NetworkSnapshot {
            ethernet: vec![EthernetInterface {
                name: "eth0".into(),
                state: LinkState::Up,
                addresses: vec!["10.0.2.15/24".into()],
                mac: None,
            }],
            wifi: WifiState::Available(WifiStation {
                device_path: "/net/connman/iwd/0/2".into(),
                device_name: "wlan0".into(),
                powered: true,
                state: "disconnected".into(),
                scanning: false,
                connected_ssid: connected.map(str::to_string),
                addresses: vec![],
                networks: vec![WifiNetwork {
                    path: "/net/connman/iwd/0/2/net1".into(),
                    ssid: "StudioNet".into(),
                    security: WifiSecurity::Psk,
                    signal_dbm: Some(-55),
                    connected: connected.is_some(),
                    known: false,
                    known_network_path: None,
                }],
            }),
        }
    }

    #[test]
    fn network_state_handles_busy_locking_prompt_and_connect_errors() {
        let backend = FakeNetworkBackend {
            snapshot: Mutex::new(sample_snapshot(None)),
            fail_connect: false,
        };
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        assert!(
            !state.begin_mutation("Blocked during refresh"),
            "mutation must be blocked while refresh is in flight"
        );
        assert!(
            !state.open_prompt("/net/connman/iwd/0/2/net1".into(), "StudioNet".into()),
            "prompt must be blocked while refresh is in flight"
        );
        state.finish_refresh(backend.fetch());
        assert_eq!(state.footer_status(), "Ethernet connected · Wi-Fi ready");

        assert!(state.open_prompt("/net/connman/iwd/0/2/net1".into(), "StudioNet".into()));
        assert!(state.wifi_prompt.is_some());
        assert!(
            !state.can_submit_passphrase(true, false),
            "empty passphrase cannot submit"
        );
        assert!(
            !state.can_submit_passphrase(false, true),
            "uncommitted IME composition cannot submit via Enter or Connect button"
        );
        assert!(state.can_submit_passphrase(false, false));

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        assert!(!state.can_submit_passphrase(false, false));
        assert!(!state.begin_mutation("Second op"));
        assert!(!state.open_prompt("/other".into(), "Other".into()));
        assert!(!state.async_state.can_refresh());

        let err = run_network_mutation(&backend, |b| {
            b.connect("/net/connman/iwd/0/2/net1", Some("wrong".into()))
        });
        assert!(
            state
                .finish_mutation(err, "Connected.", "Wi-Fi connection failed.")
                .is_err()
        );
        assert_eq!(state.async_state.error(), Some("Check the passphrase"));
        assert_eq!(state.footer_status(), "Wi-Fi connection failed.");

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        let ok = run_network_mutation(&backend, |b| {
            b.connect("/net/connman/iwd/0/2/net1", Some("correct-horse".into()))
        });
        assert!(
            state
                .finish_mutation(ok, "Connected to StudioNet.", "Wi-Fi connection failed.")
                .is_ok()
        );
        assert_eq!(state.async_state.error(), None);
        assert_eq!(state.footer_status(), "Connected to StudioNet.");
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Wi-Fi connected · StudioNet");
    }
}
