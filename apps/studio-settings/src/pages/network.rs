// SPDX-License-Identifier: MIT
//! Network page: wired Ethernet inspection and Wi-Fi management via `NetworkBackend`
//! and the shared masked `crowbar_ui::TextInput`.

mod action;
mod controls;
mod view;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::network::NetworkBackend;
use crate::pages::common::{message_card, page_header, tab_focus};
use crate::pages::{PageId, SettingsPage};
use crate::theme::Palette;
use async_channel::{Receiver, Sender};
use crowbar_actions::network::{LinkState, MAX_PASSPHRASE, NetworkSnapshot, WifiNetwork, WifiState};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{Context, Div, Entity, FocusHandle, Subscription, Window, div, prelude::*};
use std::sync::Arc;

fn outline(net: &NetworkSnapshot) -> (bool, Option<(bool, bool, &str)>) {
    let wired = net.ethernet.iter().any(|link| link.state == LinkState::Up);
    let wifi = match &net.wifi {
        WifiState::Available(st) => Some((
            st.powered,
            st.scanning,
            st.connected_ssid.as_deref().unwrap_or_default(),
        )),
        WifiState::Unavailable { .. } => None,
    };
    (wired, wifi)
}

/// Pure, GPUI-independent state machine for the Network page.
pub(crate) struct NetworkState {
    pub(crate) async_state: AsyncState<NetworkSnapshot>,
    wifi_prompt: Option<WifiNetwork>,
    completed: Option<&'static str>,
    /// Whether Wi-Fi changed while the page read it or changed it itself, so
    /// which came last is not known.
    overtaken: bool,
    /// How many times the page has begun to read or change Wi-Fi.
    round: u64,
}

impl NetworkState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            wifi_prompt: None,
            completed: None,
            overtaken: false,
            round: 0,
        }
    }

    /// The round to read again in, when a change overtook the page.
    fn take_overtaken(&mut self) -> Option<u64> {
        std::mem::take(&mut self.overtaken).then_some(self.round)
    }

    /// Takes a reading begun in `round`, unless the page has begun something
    /// newer since.
    fn apply_read_again(&mut self, round: u64, snapshot: NetworkSnapshot) -> bool {
        round == self.round && self.apply_synced_snapshot(snapshot)
    }

    /// Takes a change made elsewhere. It leaves an open prompt, an error and
    /// a change under way as they are, and ends a status only when what it
    /// said of the connection may no longer hold.
    pub(crate) fn apply_synced_snapshot(&mut self, snapshot: NetworkSnapshot) -> bool {
        let in_flight = self.async_state.is_in_flight();
        self.overtaken |= in_flight;
        let before = self.async_state.value();
        if before == Some(&snapshot) {
            return false;
        }
        if !in_flight && self.async_state.error().is_none() && before.map(outline) != Some(outline(&snapshot)) {
            self.async_state.status.clear();
        }
        self.async_state.sync_value(snapshot);
        true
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
        let begun = self.async_state.begin_refresh();
        self.start_round(begun)
    }

    fn start_round(&mut self, begun: bool) -> bool {
        if begun {
            self.overtaken = false;
            self.round += 1;
        }
        begun
    }

    pub(crate) fn finish_refresh(&mut self, snapshot: NetworkSnapshot) {
        self.completed = None;
        self.async_state.finish_ready(snapshot);
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        let begun = self.async_state.begin_mutation(pending_status);
        self.start_round(begun)
    }

    pub(crate) fn finish_mutation(
        &mut self,
        result: Result<NetworkSnapshot, String>,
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
            Err(msg) => {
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
        if self.wifi_prompt.is_some() {
            return Some("Enter passphrase");
        }
        let net = self.async_state.value()?;
        let wired = net.ethernet.iter().any(|link| link.state == LinkState::Up);
        Some(match &net.wifi {
            WifiState::Unavailable { .. } if wired => "Wi-Fi unavailable",
            WifiState::Unavailable { .. } => "Not connected",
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
        if let Some(network) = &self.wifi_prompt {
            return format!("Enter the passphrase for {}.", network.ssid);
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
            WifiState::Unavailable { .. } if wired => "Wi-Fi unavailable",
            WifiState::Unavailable { .. } => "No active network connection",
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
    changes: Sender<NetworkSnapshot>,
    unread: Option<Receiver<NetworkSnapshot>>,
    scan_focus: FocusHandle,
    adapter: Option<String>,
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
            TextInput::new_masked("Passphrase", MAX_PASSPHRASE, cx)
                .with_style(TextInputStyle::Bare)
                .with_text_size(13.)
                .with_line_height(17.)
                .with_aria_label("Wi-Fi passphrase")
        });
        let passphrase_sub = cx.subscribe_in(
            &passphrase_input,
            window,
            |this: &mut Settings, _, event, window, cx| {
                this.pages.network.handle_passphrase_event(*event, window, cx);
            },
        );
        let (changes, unread) = async_channel::unbounded();
        Self {
            state: NetworkState::new(),
            backend,
            changes,
            unread: Some(unread),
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
}

impl Settings {
    pub(crate) fn sync_network(&mut self, snapshot: NetworkSnapshot, cx: &mut Context<Self>) {
        let shown = self.pages.network.state.apply_synced_snapshot(snapshot);
        self.network_synced(shown, cx);
    }

    fn network_synced(&mut self, shown: bool, cx: &mut Context<Self>) {
        if shown {
            if self.page == PageId::Network && !self.navigation.browsing {
                self.navigation.reveal = true;
            }
            log::info!("STUDIO event=network-synced");
            cx.notify();
        }
    }
}

impl NetworkPage {
    fn take_changes(&mut self, cx: &mut Context<Settings>) {
        let Some(unread) = self.unread.take() else { return };
        cx.spawn(async move |this, cx| {
            while let Ok(snapshot) = unread.recv().await {
                if this.update(cx, |this, cx| this.sync_network(snapshot, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn read_if_overtaken(&mut self, cx: &mut Context<Settings>) {
        let Some(round) = self.state.take_overtaken() else {
            return;
        };
        let backend = Arc::clone(&self.backend);
        let task = cx.background_executor().spawn(async move { backend.fetch() });
        cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            let _ = this.update(cx, |this, cx| {
                let shown = this.pages.network.state.apply_read_again(round, snapshot);
                this.network_synced(shown, cx);
            });
        })
        .detach();
    }
}

impl SettingsPage for NetworkPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        self.take_changes(cx);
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
        let changes = self.changes.clone();
        cx.notify();
        let task = cx.background_executor().spawn(async move {
            backend.follow(&changes);
            backend.fetch()
        });
        cx.spawn(async move |this, cx| {
            let snapshot = task.await;
            let _ = this.update(cx, |this, cx| {
                let wifi_label = match &snapshot.wifi {
                    WifiState::Available(_) => "available",
                    WifiState::Unavailable { .. } => "unavailable",
                };
                log::info!(
                    "STUDIO event=network-loaded ethernet={} wifi={wifi_label}",
                    snapshot.ethernet.len()
                );
                this.pages.network.state.finish_refresh(snapshot);
                this.pages.network.read_if_overtaken(cx);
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
            WifiState::Unavailable { reason } => view::unavailable(reason, p, window),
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
    use crowbar_actions::network::{EthernetInterface, WifiSecurity, WifiStation};

    fn sample_snapshot(connected: bool) -> NetworkSnapshot {
        NetworkSnapshot {
            ethernet: vec![EthernetInterface {
                name: "eth0".into(),
                state: LinkState::Up,
                addresses: vec!["10.0.2.15/24".into()],
                mac: None,
            }],
            wifi: WifiState::Available(WifiStation {
                adapter: "wlan0".into(),
                powered: true,
                scanning: false,
                connected_ssid: connected.then(|| "StudioNet".into()),
                addresses: vec![],
                networks: vec![sample_network(connected)],
            }),
        }
    }

    fn sample_network(connected: bool) -> WifiNetwork {
        WifiNetwork {
            ssid: "StudioNet".into(),
            security: WifiSecurity::Psk,
            signal_dbm: Some(-55),
            connected,
            joining: false,
            known: false,
        }
    }

    #[test]
    fn network_state_handles_busy_locking_prompt_and_connect_errors() {
        let network = sample_network(false);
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
        state.finish_refresh(sample_snapshot(false));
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
        assert_eq!(state.footer_status(), "Enter the passphrase for StudioNet.");
        assert_eq!(state.compact_notice(), Some("Enter passphrase"));
        assert!(state.clear_prompt());

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        assert!(!state.can_submit_passphrase(false, false));
        assert!(!state.begin_mutation("Second op"));
        assert!(!state.open_prompt(WifiNetwork {
            ssid: "Other".into(),
            ..network
        }));
        assert!(!state.async_state.can_refresh());

        let failed = "Wi-Fi connection failed.";
        assert!(
            state
                .finish_mutation(Err("Check the passphrase".into()), "Connected.", "Connected", failed)
                .is_err()
        );
        assert_eq!(state.async_state.error(), Some("Check the passphrase"));
        assert_eq!(state.footer_status(), failed);

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        assert!(
            state
                .finish_mutation(
                    Ok(sample_snapshot(true)),
                    "Connected to StudioNet.",
                    "Connected",
                    failed
                )
                .is_ok()
        );
        assert_eq!(state.async_state.error(), None);
        assert_eq!(state.footer_status(), "Connected to StudioNet.");
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Wi-Fi connected · StudioNet");
    }

    #[test]
    fn a_synced_change_ends_only_what_it_makes_untrue_and_marks_what_it_overtakes() {
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        state.finish_refresh(sample_snapshot(false));
        assert!(!state.apply_synced_snapshot(sample_snapshot(false)));
        assert!(!state.overtaken);

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        assert!(!state.apply_synced_snapshot(sample_snapshot(false)));
        assert!(
            state.overtaken,
            "even an unchanged state may be newer than the page's own"
        );
        assert!(state.async_state.busy);
        assert!(
            state
                .finish_mutation(Ok(sample_snapshot(true)), "Connected to StudioNet.", "Connected", "")
                .is_ok()
        );
        let mut weaker = sample_snapshot(true);
        if let WifiState::Available(station) = &mut weaker.wifi {
            station.networks[0].signal_dbm = Some(-70);
            station.addresses.push("192.0.2.20/24".into());
        }
        assert!(state.apply_synced_snapshot(weaker));
        assert_eq!(state.footer_status(), "Connected to StudioNet.");
        assert!(state.apply_synced_snapshot(sample_snapshot(false)));
        assert_eq!(state.footer_status(), "Ethernet connected · Wi-Fi ready");

        assert!(state.begin_mutation("Scanning…"));
        assert!(!state.overtaken);
        assert!(
            state
                .finish_mutation(Err("No".into()), "", "", "Wi-Fi scan failed.")
                .is_err()
        );
        assert!(state.apply_synced_snapshot(sample_snapshot(true)));
        assert_eq!(state.async_state.error(), Some("No"));
        assert_eq!(state.footer_status(), "Wi-Fi scan failed.");
    }

    #[test]
    fn a_read_again_is_dropped_once_the_page_has_begun_something_newer() {
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        state.apply_synced_snapshot(sample_snapshot(false));
        state.finish_refresh(sample_snapshot(false));
        let round = state.take_overtaken().unwrap();
        assert_eq!(state.take_overtaken(), None);

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        assert!(!state.begin_refresh());
        assert!(!state.apply_read_again(round, sample_snapshot(false)));
        state
            .finish_mutation(Ok(sample_snapshot(true)), "Connected to StudioNet.", "Connected", "")
            .unwrap();
        assert!(!state.apply_read_again(round, sample_snapshot(false)));
        assert_eq!(state.async_state.value(), Some(&sample_snapshot(true)));
        assert!(state.apply_read_again(state.round, sample_snapshot(false)));
    }

    #[test]
    fn a_typed_passphrase_moves_whole_into_a_secret() {
        let secret = action::typed_secret("example only".into());
        assert_eq!(secret.as_bytes(), b"example only");
        assert_eq!(secret.capacity(), secret.len());
    }
}
