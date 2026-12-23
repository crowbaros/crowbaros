// SPDX-License-Identifier: MIT
//! Network page: wired Ethernet inspection and Wi-Fi management via `NetworkBackend`
//! and the shared masked `crowbar_ui::TextInput`.

mod action;
mod controls;
mod view;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::latest::{Begun, Latest};
use crate::network::{NetworkBackend, security_label};
use crate::pages::common::{message_card, page_header, tab_focus};
use crate::pages::{PageId, SettingsPage};
use crate::theme::Palette;
use async_channel::{Receiver, Sender};
use crowbar_actions::network::{LinkState, MAX_PASSPHRASE, NetworkSnapshot, WifiNetwork, WifiState};
use crowbar_ui::{TextInput, TextInputEvent, TextInputStyle};
use gpui::{Context, Div, Entity, FocusHandle, Subscription, Window, div, prelude::*};
use std::sync::Arc;
use std::time::Instant;

/// What the page says of the connection, which a status may speak of too. A
/// scan is told apart from it.
#[derive(PartialEq)]
struct Outline<'a> {
    wired: bool,
    wifi: Option<Wifi<'a>>,
}

#[derive(PartialEq)]
struct Wifi<'a> {
    powered: bool,
    connected: Option<&'a str>,
    joining: Option<&'a str>,
}

fn outline(net: &NetworkSnapshot) -> Outline<'_> {
    let wired = net.ethernet.iter().any(|link| link.state == LinkState::Up);
    let wifi = match &net.wifi {
        WifiState::Available(st) => Some(Wifi {
            powered: st.powered,
            connected: st.connected_ssid.as_deref(),
            joining: st.joining().map(|net| net.ssid.as_str()),
        }),
        WifiState::Unavailable { .. } => None,
    };
    Outline { wired, wifi }
}

fn scanning(net: &NetworkSnapshot) -> bool {
    matches!(&net.wifi, WifiState::Available(st) if st.scanning)
}

/// Why the page closed a passphrase form that nobody canceled.
#[derive(Debug, PartialEq, Eq)]
struct Closed {
    prompt: WifiNetwork,
    adapter: Option<String>,
    status: String,
    notice: &'static str,
}

impl Closed {
    /// Whether this is still why the form could not be submitted.
    fn holds(&self, now: &WifiState) -> bool {
        why_closed(&self.prompt, self.adapter.as_deref(), now).as_ref() == Some(self)
    }
}

/// Why a form for `prompt`, opened on `adapter`, can no longer be submitted,
/// or none while it can.
fn why_closed(prompt: &WifiNetwork, adapter: Option<&str>, now: &WifiState) -> Option<Closed> {
    let because = |status: String, notice| {
        Some(Closed {
            prompt: prompt.clone(),
            adapter: adapter.map(str::to_owned),
            status,
            notice,
        })
    };
    let ssid = &prompt.ssid;
    let station = match now {
        WifiState::Available(station) => station,
        WifiState::Unavailable { .. } => {
            return because("Wi-Fi is no longer available.".into(), "Wi-Fi unavailable");
        }
    };
    if !station.powered {
        return because("Wi-Fi is off.".into(), "Wi-Fi off");
    }
    if adapter != Some(station.adapter.as_str()) {
        return because(
            "The Wi-Fi adapter has changed. Choose the network again.".into(),
            "Adapter changed",
        );
    }
    let same_name = |net: &&WifiNetwork| net.ssid == *ssid;
    match station.networks.iter().find(|net| net.name() == prompt.name()) {
        Some(net) if net.connected => because(format!("Wi-Fi is already connected to {ssid}."), "Wi-Fi connected"),
        Some(net) if net.joining => because(format!("Wi-Fi is already connecting to {ssid}."), "Connecting…"),
        Some(net) if net.known => because(format!("{ssid} is already saved."), "Already saved"),
        Some(_) => None,
        None if station.networks.iter().any(|net| same_name(&net)) => because(
            format!(
                "{ssid} is no longer available with {} security.",
                security_label(&prompt.security)
            ),
            "Security changed",
        ),
        None => because(format!("{ssid} is no longer available."), "Not in range"),
    }
}

/// Pure, GPUI-independent state machine for the Network page.
pub(crate) struct NetworkState {
    pub(crate) async_state: AsyncState<NetworkSnapshot>,
    wifi_prompt: Option<WifiNetwork>,
    completed: Option<&'static str>,
    /// Why a form closed while the page read or changed Wi-Fi, to be said once
    /// that is over.
    closed: Option<Closed>,
    /// Why a form closed, while the status says it.
    told: Option<Closed>,
    /// Whether a reading the page did not ask for came while it read or made
    /// a change, or came late, so the page has to read again.
    overtaken: bool,
    latest: Latest,
}

impl NetworkState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            wifi_prompt: None,
            completed: None,
            closed: None,
            told: None,
            overtaken: false,
            latest: Latest::default(),
        }
    }

    /// Whether to read again, once nothing is under way.
    fn take_overtaken(&mut self) -> bool {
        !self.async_state.is_in_flight() && std::mem::take(&mut self.overtaken)
    }

    /// Takes a reading the page did not ask for. It leaves an open prompt, an
    /// error and a change under way as they are, and ends a status only when
    /// what it said of the connection may no longer hold. Why a form closed
    /// outlasts a scan. A reading older than what the page shows is dropped,
    /// and the page reads again.
    pub(crate) fn apply_synced(&mut self, reading: Begun<NetworkSnapshot>) -> bool {
        let in_flight = self.async_state.is_in_flight();
        let newest = self.latest.take(reading.at);
        self.overtaken |= in_flight || !newest;
        if !newest {
            return false;
        }
        let snapshot = reading.value;
        let before = self.async_state.value();
        if before == Some(&snapshot) {
            return false;
        }
        let stands = before.is_some_and(|before| {
            outline(before) == outline(&snapshot)
                && match &self.told {
                    Some(why) => why.holds(&snapshot.wifi),
                    None => scanning(before) == scanning(&snapshot),
                }
        });
        if !in_flight && self.async_state.error().is_none() && !stands {
            self.async_state.status.clear();
            self.told = None;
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
        self.told = None;
        true
    }

    pub(crate) fn clear_prompt(&mut self) -> bool {
        self.wifi_prompt.take().is_some()
    }

    /// Why the open prompt can no longer be submitted. `adapter` is the one it
    /// was opened on.
    fn prompt_closed(&self, adapter: Option<&str>) -> Option<Closed> {
        why_closed(self.wifi_prompt.as_ref()?, adapter, &self.async_state.value()?.wifi)
    }

    /// Closes the prompt and says why, once nothing is under way.
    fn close_prompt(&mut self, why: Closed) {
        self.clear_prompt();
        self.closed = Some(why);
        if !self.async_state.is_in_flight() {
            self.say_closed();
        }
    }

    fn say_closed(&mut self) {
        if let Some(why) = self.closed.take() {
            self.async_state.status.clone_from(&why.status);
            self.completed = Some(why.notice);
            self.told = Some(why);
        }
    }

    pub(crate) fn can_submit_passphrase(&self, is_empty: bool, is_composing: bool) -> bool {
        self.wifi_prompt.is_some() && !self.async_state.is_in_flight() && !is_empty && !is_composing
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        let begun = self.async_state.begin_refresh();
        if begun {
            self.overtaken = false;
            self.told = None;
        }
        begun
    }

    pub(crate) fn finish_refresh(&mut self, reading: Begun<NetworkSnapshot>) {
        self.completed = None;
        if self.latest.take(reading.at) {
            self.async_state.finish_ready(reading.value);
        } else {
            self.async_state.finish_kept();
        }
        self.say_closed();
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        let begun = self.async_state.begin_mutation(pending_status);
        if begun {
            self.overtaken = false;
            self.told = None;
        }
        begun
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
                self.latest.take(Instant::now());
                self.completed = Some(notice);
                self.async_state.finish_mutation_ok(snapshot, done_status);
                self.say_closed();
                Ok(())
            }
            Err(msg) => {
                self.completed = None;
                self.closed = None;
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
            WifiState::Available(st) if st.joining().is_some() => "Connecting…",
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
            WifiState::Available(st) if let Some(net) = st.joining() => return format!("Connecting to {}…", net.ssid),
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
    changes: Sender<Begun<NetworkSnapshot>>,
    unread: Option<Receiver<Begun<NetworkSnapshot>>>,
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

    #[cfg(test)]
    pub(crate) fn has_no_passphrase(&self, cx: &gpui::App) -> bool {
        self.passphrase_input.read(cx).is_empty()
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
    /// Shows a reading that the page did not ask for.
    pub(crate) fn sync_network(&mut self, reading: Begun<NetworkSnapshot>, cx: &mut Context<Self>) {
        let page = &mut self.pages.network;
        let shown = page.state.apply_synced(reading);
        page.read_if_overtaken(cx);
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
            while let Ok(reading) = unread.recv().await {
                if this.update(cx, |this, cx| this.sync_network(reading, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
    }

    fn read_if_overtaken(&mut self, cx: &mut Context<Settings>) {
        if !self.state.take_overtaken() {
            return;
        }
        let backend = Arc::clone(&self.backend);
        let task = cx
            .background_executor()
            .spawn(async move { Begun::read(|| backend.fetch()) });
        cx.spawn(async move |this, cx| {
            let reading = task.await;
            let _ = this.update(cx, |this, cx| this.sync_network(reading, cx));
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
            Begun::read(|| backend.fetch())
        });
        cx.spawn(async move |this, cx| {
            let reading = task.await;
            let _ = this.update(cx, |this, cx| {
                let snapshot = &reading.value;
                let wifi_label = match &snapshot.wifi {
                    WifiState::Available(_) => "available",
                    WifiState::Unavailable { .. } => "unavailable",
                };
                log::info!(
                    "STUDIO event=network-loaded ethernet={} wifi={wifi_label}",
                    snapshot.ethernet.len()
                );
                this.pages.network.state.finish_refresh(reading);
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
    use std::time::Duration;

    fn now(value: NetworkSnapshot) -> Begun<NetworkSnapshot> {
        Begun::read(|| value)
    }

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
        state.finish_refresh(now(sample_snapshot(false)));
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
        state.finish_refresh(now(sample_snapshot(false)));
        assert!(!state.apply_synced(now(sample_snapshot(false))));
        assert!(!state.overtaken);

        assert!(state.begin_mutation("Connecting to StudioNet…"));
        assert!(!state.apply_synced(now(sample_snapshot(false))));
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
        assert!(state.apply_synced(now(weaker)));
        assert_eq!(state.footer_status(), "Connected to StudioNet.");
        assert!(state.apply_synced(now(sample_snapshot(false))));
        assert_eq!(state.footer_status(), "Ethernet connected · Wi-Fi ready");

        assert!(state.begin_mutation("Scanning…"));
        assert!(!state.overtaken);
        assert!(
            state
                .finish_mutation(Err("No".into()), "", "", "Wi-Fi scan failed.")
                .is_err()
        );
        assert!(state.apply_synced(now(sample_snapshot(true))));
        assert_eq!(state.async_state.error(), Some("No"));
        assert_eq!(state.footer_status(), "Wi-Fi scan failed.");
    }

    #[test]
    fn an_older_reading_never_replaces_a_newer_one_and_is_followed_by_another() {
        let start = Instant::now();
        let begun = |after: u64, connected| Begun {
            at: start + Duration::from_secs(after),
            value: sample_snapshot(connected),
        };
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        assert!(state.apply_synced(begun(2, true)));
        assert!(!state.take_overtaken(), "nothing is read while the page is reading");
        state.finish_refresh(begun(1, false));
        assert!(!state.async_state.is_in_flight());
        assert_eq!(state.async_state.value(), Some(&sample_snapshot(true)));
        assert!(state.take_overtaken());

        assert!(!state.apply_synced(begun(1, false)));
        assert_eq!(state.async_state.value(), Some(&sample_snapshot(true)));
        assert!(state.take_overtaken());
        assert!(!state.take_overtaken());
        assert!(state.apply_synced(begun(3, false)));
        assert!(!state.take_overtaken());
    }

    #[test]
    fn a_reading_begun_before_a_change_of_the_pages_own_ended_does_not_undo_it() {
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        state.finish_refresh(now(sample_snapshot(false)));
        assert!(state.begin_mutation("Connecting to StudioNet…"));
        let during = now(sample_snapshot(false));
        state
            .finish_mutation(Ok(sample_snapshot(true)), "Connected to StudioNet.", "Connected", "")
            .unwrap();
        assert!(!state.take_overtaken());
        assert!(!state.apply_synced(during));
        assert_eq!(state.async_state.value(), Some(&sample_snapshot(true)));
        assert_eq!(state.footer_status(), "Connected to StudioNet.");
        assert!(state.take_overtaken());
    }

    fn joining() -> NetworkSnapshot {
        let mut snapshot = sample_snapshot(false);
        station(&mut snapshot).networks[0].joining = true;
        snapshot
    }

    fn station(snapshot: &mut NetworkSnapshot) -> &mut WifiStation {
        let WifiState::Available(station) = &mut snapshot.wifi else {
            panic!("the sample has Wi-Fi")
        };
        station
    }

    #[test]
    fn a_network_being_joined_is_told_and_ends_an_earlier_status() {
        let mut state = NetworkState::new();
        assert!(state.begin_refresh());
        state.finish_refresh(now(sample_snapshot(true)));
        assert!(state.begin_mutation("Disconnecting Wi-Fi…"));
        state
            .finish_mutation(Ok(sample_snapshot(false)), "Wi-Fi disconnected.", "Disconnected", "")
            .unwrap();
        assert_eq!(state.footer_status(), "Wi-Fi disconnected.");
        let mut scanning = joining();
        station(&mut scanning).scanning = true;
        for snapshot in [joining(), scanning] {
            assert!(state.apply_synced(now(snapshot)));
            assert_eq!(state.footer_status(), "Connecting to StudioNet…");
            assert_eq!(state.compact_notice(), Some("Connecting…"));
        }
        assert!(state.apply_synced(now(sample_snapshot(true))));
        assert_eq!(state.footer_status(), "Wi-Fi connected · StudioNet");
    }

    #[test]
    fn a_form_closes_only_when_it_can_no_longer_be_submitted_and_says_why() {
        type Change = fn(&mut WifiStation);
        let prompt = sample_network(false);
        let why = |adapter, change: Change| {
            let mut snapshot = sample_snapshot(false);
            change(station(&mut snapshot));
            why_closed(&prompt, adapter, &snapshot.wifi).map(|why| why.status)
        };
        let here = Some("wlan0");
        for change in [
            (|_| {}) as Change,
            |st| st.scanning = true,
            |st| st.networks[0].signal_dbm = None,
        ] {
            assert_eq!(why(here, change), None);
        }
        for (change, status) in [
            (
                (|st| st.networks.clear()) as Change,
                "StudioNet is no longer available.",
            ),
            (
                |st| st.networks[0].security = WifiSecurity::Open,
                "StudioNet is no longer available with WPA security.",
            ),
            (
                |st| st.networks[0].joining = true,
                "Wi-Fi is already connecting to StudioNet.",
            ),
            (
                |st| {
                    st.networks[0].connected = true;
                    st.networks[0].known = true;
                },
                "Wi-Fi is already connected to StudioNet.",
            ),
            (|st| st.networks[0].known = true, "StudioNet is already saved."),
            (
                |st| {
                    st.powered = false;
                    st.networks.clear();
                },
                "Wi-Fi is off.",
            ),
            (
                |st| st.adapter = "wlan1".into(),
                "The Wi-Fi adapter has changed. Choose the network again.",
            ),
        ] {
            assert_eq!(why(here, change).as_deref(), Some(status));
        }
        let gone = WifiState::Unavailable {
            reason: "Wi-Fi service (iwd) is not running.".into(),
        };
        assert_eq!(
            why_closed(&prompt, here, &gone).unwrap().status,
            "Wi-Fi is no longer available."
        );
    }

    #[test]
    fn a_form_that_closes_during_a_scan_or_a_refresh_says_why_once_that_ends() {
        type Begin = fn(&mut NetworkState) -> bool;
        type Finish = fn(&mut NetworkState);
        let begin_and_finish: [(Begin, Finish); 2] = [
            (NetworkState::begin_refresh, |state| {
                state.finish_refresh(now(sample_snapshot(false)));
            }),
            (
                |state| state.begin_mutation("Scanning for Wi-Fi networks…"),
                |state| {
                    state
                        .finish_mutation(Ok(sample_snapshot(false)), "Wi-Fi scan updated.", "Scan updated", "")
                        .unwrap();
                },
            ),
        ];
        for (begin, finish) in begin_and_finish {
            let mut state = NetworkState::new();
            assert!(state.begin_refresh());
            state.finish_refresh(now(sample_snapshot(false)));
            assert!(state.open_prompt(WifiNetwork {
                ssid: "CoffeeShop".into(),
                ..sample_network(false)
            }));
            assert!(begin(&mut state));
            let why = state.prompt_closed(Some("wlan0")).unwrap();
            state.close_prompt(why);
            assert!(state.async_state.is_in_flight());
            finish(&mut state);
            assert_eq!(state.footer_status(), "CoffeeShop is no longer available.");
            assert_eq!(state.compact_notice(), Some("Not in range"));
            assert_eq!(state.prompt_closed(Some("wlan0")), None);
        }
    }

    #[test]
    fn why_a_form_closed_outlasts_a_scan_but_not_the_reason_itself() {
        type Change = fn(&mut WifiStation);
        let coffee = || WifiNetwork {
            ssid: "CoffeeShop".into(),
            ..sample_network(false)
        };
        let gone = "CoffeeShop is no longer available.";
        let ready = "Ethernet connected · Wi-Fi ready";
        for (change, status) in [
            ((|_| {}) as Change, gone),
            (|st| st.networks[0].signal_dbm = None, gone),
            (
                |st| {
                    st.networks.push(WifiNetwork {
                        ssid: "CoffeeShop".into(),
                        ..st.networks[0].clone()
                    });
                },
                ready,
            ),
            (|st| st.networks[0].joining = true, "Connecting to StudioNet…"),
            (|st| st.powered = false, "Ethernet connected · Wi-Fi off"),
        ] {
            let mut state = NetworkState::new();
            let mut snapshot = sample_snapshot(false);
            station(&mut snapshot).networks.push(coffee());
            assert!(state.begin_refresh());
            state.finish_refresh(now(snapshot.clone()));
            assert!(state.open_prompt(coffee()));
            station(&mut snapshot).scanning = true;
            station(&mut snapshot).networks.pop();
            assert!(state.apply_synced(now(snapshot.clone())));
            let why = state.prompt_closed(Some("wlan0")).unwrap();
            state.close_prompt(why);
            assert_eq!(state.footer_status(), gone);

            station(&mut snapshot).scanning = false;
            change(station(&mut snapshot));
            assert!(state.apply_synced(now(snapshot.clone())));
            assert_eq!(state.footer_status(), status);
            assert_eq!(state.compact_notice() == Some("Not in range"), status == gone);

            assert!(state.begin_mutation("Scanning…"));
            station(&mut snapshot).scanning = true;
            state
                .finish_mutation(Ok(snapshot.clone()), "Scanning…", "Scanning…", "")
                .unwrap();
            station(&mut snapshot).scanning = false;
            assert!(state.apply_synced(now(snapshot)));
            assert_ne!(state.footer_status(), "Scanning…");
        }
    }

    #[test]
    fn a_typed_passphrase_moves_whole_into_a_secret() {
        let secret = action::typed_secret("example only".into());
        assert_eq!(secret.as_bytes(), b"example only");
        assert_eq!(secret.capacity(), secret.len());
    }

    #[test]
    fn wiping_what_was_typed_reaches_the_room_after_it() {
        let mut bytes = Vec::with_capacity(64);
        bytes.extend_from_slice(b"example only");
        bytes.truncate(3);
        let place = bytes.as_ptr();
        action::wipe_with_room(&mut bytes);
        assert_eq!(bytes.as_ptr(), place);
        assert!(bytes.len() >= 64 && bytes.len() == bytes.capacity());
        assert!(bytes.iter().all(|byte| *byte == 0));
    }
}
