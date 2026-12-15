// SPDX-License-Identifier: MIT
//! Network page: wired Ethernet inspection and Wi-Fi management via `NetworkBackend`
//! and the shared masked `crowbar_ui::TextInput`.

mod action;
mod controls;
use action::{Action, Adapter};
mod view;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::network::{LinkState, NetworkBackend, NetworkError, NetworkSnapshot, WifiNetwork, WifiState};
use crate::pages::SettingsPage;
use crate::pages::common::{message_card, page_header, tab_focus};
use crate::theme::Palette;
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{Context, Div, Entity, FocusHandle, Focusable, Subscription, Window, div, prelude::*};
use std::sync::Arc;

pub(crate) const MAX_WIFI_PASSPHRASE: usize = 63;

/// Pure, GPUI-independent state machine for the Network page.
pub(crate) struct NetworkState {
    pub(crate) async_state: AsyncState<NetworkSnapshot>,
    wifi_prompt: Option<WifiNetwork>,
    completed: Option<&'static str>,
}

impl NetworkState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            wifi_prompt: None,
            completed: None,
        }
    }

    pub(crate) fn open_prompt(&mut self, network: WifiNetwork) -> bool {
        if self.async_state.is_in_flight() {
            return false;
        }
        self.wifi_prompt = Some(network);
        self.async_state.error = None;
        self.async_state.status.clear();
        self.completed = None;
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
        self.completed = None;
        self.async_state.finish_ready(snapshot);
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        self.async_state.begin_mutation(pending_status)
    }

    pub(crate) fn finish_mutation(
        &mut self,
        result: Result<NetworkSnapshot, NetworkError>,
        done_status: impl Into<String>,
        notice: &'static str,
        fail_status: impl Into<String>,
    ) -> Result<(), String> {
        match result {
            Ok(snapshot) => {
                self.completed = Some(notice);
                self.async_state.finish_mutation_ok(snapshot, done_status);
                Ok(())
            }
            Err(err) => {
                let msg = err.message().to_string();
                self.completed = None;
                self.async_state.finish_mutation_err(msg.clone(), fail_status);
                Err(msg)
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<&'static str> {
        if self.async_state.is_loading() {
            return Some("Reading…");
        }
        if self.async_state.busy {
            return Some("Working…");
        }
        if !self.async_state.status.is_empty() {
            return self.completed;
        }
        let net = self.async_state.value()?;
        let wired = net.ethernet.iter().any(|link| link.state == LinkState::Up);
        Some(match &net.wifi {
            WifiState::Unavailable(_) if wired => "Wi-Fi unavailable",
            WifiState::Unavailable(_) => "Not connected",
            WifiState::Available(st) if !st.powered => "Wi-Fi off",
            WifiState::Available(st) if st.scanning => "Scanning…",
            WifiState::Available(st) if st.connected_ssid.is_some() => "Wi-Fi connected",
            WifiState::Available(_) => "Wi-Fi ready",
        })
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            return self.async_state.status.clone();
        }
        if self.async_state.is_loading() {
            return "Reading network interfaces…".into();
        }
        let Some(net) = self.async_state.value() else {
            return "Network ready".into();
        };
        let wired = net.ethernet.iter().any(|link| link.state == LinkState::Up);
        let wireless = match &net.wifi {
            WifiState::Available(st) if !st.powered => "Wi-Fi off",
            WifiState::Available(st) if st.connected_ssid.is_some() => {
                return format!("Wi-Fi connected · {}", st.connected_ssid.as_deref().unwrap_or_default());
            }
            WifiState::Available(st) if st.scanning => "Scanning for Wi-Fi networks…",
            WifiState::Available(_) => "Wi-Fi ready",
            WifiState::Unavailable(_) if wired => "Wi-Fi unavailable",
            WifiState::Unavailable(_) => "No active network connection",
        };
        if wired {
            format!("Ethernet connected · {wireless}")
        } else {
            wireless.into()
        }
    }
}

pub(crate) struct NetworkPage {
    pub(crate) state: NetworkState,
    backend: Arc<dyn NetworkBackend>,
    scan_focus: FocusHandle,
    adapter: Option<Adapter>,
    rows: Vec<controls::Row>,
    expanded: Option<FocusHandle>,
    show: FocusHandle,
    cancel: FocusHandle,
    submit: FocusHandle,
    passphrase_input: Entity<TextInput>,
    _passphrase_sub: Subscription,
}

impl NetworkPage {
    pub(crate) fn new(backend: Arc<dyn NetworkBackend>, window: &mut Window, cx: &mut Context<Settings>) -> Self {
        let passphrase_input = cx.new(|cx| {
            TextInput::new_masked("Passphrase", MAX_WIFI_PASSPHRASE, cx)
                .with_style(TextInputStyle::Bare)
                .with_text_size(13.)
                .with_line_height(20.)
                .with_aria_label("Wi-Fi passphrase")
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
            adapter: None,
            rows: Vec::new(),
            expanded: None,
            show: tab_focus(cx),
            cancel: tab_focus(cx),
            submit: tab_focus(cx),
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

    fn open_prompt(&mut self, network: WifiNetwork, window: &mut Window, cx: &mut Context<Settings>) {
        if !self.state.open_prompt(network) {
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

    fn submit_passphrase(&mut self, window: Option<&mut Window>, cx: &mut Context<Settings>) -> bool {
        let input = self.passphrase_input.read(cx);
        if !self.state.can_submit_passphrase(input.is_empty(), input.is_composing()) {
            return false;
        }
        let Some(prompt) = self.state.wifi_prompt.clone() else {
            return false;
        };
        let secret = self.passphrase_input.update(cx, crowbar_ui::TextInput::take_text);
        self.clear_prompt(window, cx);
        self.mutate_network(Action::Connect(prompt, Some(secret)), cx);
        true
    }

    fn mutate_network(&mut self, action: Action, cx: &mut Context<Settings>) {
        let Some(adapter) = self.adapter.clone() else { return };
        let meta = action.feedback();
        if !self.state.begin_mutation(meta.pending_status) {
            return;
        }
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { action.run(backend.as_ref(), &adapter) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this
                    .pages
                    .network
                    .state
                    .finish_mutation(result, meta.done_status, meta.notice, meta.fail_status)
                {
                    Ok(()) => log::info!("STUDIO event={}", meta.ok_event),
                    Err(msg) => log::warn!("STUDIO event={} {msg}", meta.fail_event),
                }
                cx.notify();
            });
        })
        .detach();
    }
}

impl SettingsPage for NetworkPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.expanded = None;
        self.clear_prompt(None, cx);
    }

    fn prepare_render(&mut self, p: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.prepare_controls(window, fallback, cx);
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
        if self.clear_prompt(Some(window), cx) || self.collapse(window, cx) {
            cx.notify();
            true
        } else {
            false
        }
    }

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div().flex().flex_col().gap_4().children(page_header(
            "Network",
            "Check your connection and choose a Wi-Fi network.",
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

        let ethernet = view::ethernet(&snapshot.ethernet, p, window);
        let wireless = match &snapshot.wifi {
            WifiState::Unavailable(reason) => view::unavailable(reason, p, window),
            WifiState::Available(station) => self.wifi_station_card(station, p, window, cx),
        };
        if matches!(&snapshot.wifi, WifiState::Available(_))
            && !snapshot.ethernet.iter().any(|link| link.state == LinkState::Up)
        {
            page.child(wireless).child(ethernet)
        } else {
            page.child(ethernet).child(wireless)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::{EthernetInterface, WifiNetwork, WifiSecurity, WifiStation};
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
        let WifiState::Available(station) = backend.fetch().wifi else {
            unreachable!()
        };
        let adapter = Adapter::from(&station);
        let network = station.networks[0].clone();
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        assert!(
            !state.begin_mutation("Blocked during refresh"),
            "mutation must be blocked while refresh is in flight"
        );
        assert!(
            !state.open_prompt(network.clone()),
            "prompt must be blocked while refresh is in flight"
        );
        state.finish_refresh(backend.fetch());
        assert_eq!(state.footer_status(), "Ethernet connected · Wi-Fi ready");

        assert!(state.open_prompt(network.clone()));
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
        assert!(!state.open_prompt(WifiNetwork {
            path: "/other".into(),
            ssid: "Other".into(),
            ..network.clone()
        }));
        assert!(!state.async_state.can_refresh());

        let err = Action::Connect(network.clone(), Some("wrong".into())).run(&backend, &adapter);
        assert!(
            state
                .finish_mutation(err, "Connected.", "Connected", "Wi-Fi connection failed.")
                .is_err()
        );
        assert_eq!(state.async_state.error(), Some("Check the passphrase"));
        assert_eq!(state.footer_status(), "Wi-Fi connection failed.");

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        let ok = Action::Connect(network.clone(), Some("correct-horse".into())).run(&backend, &adapter);
        assert!(
            state
                .finish_mutation(ok, "Connected to StudioNet.", "Connected", "Wi-Fi connection failed.")
                .is_ok()
        );
        assert_eq!(state.async_state.error(), None);
        assert_eq!(state.footer_status(), "Connected to StudioNet.");
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Wi-Fi connected · StudioNet");
    }
}
