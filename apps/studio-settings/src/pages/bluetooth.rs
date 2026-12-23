// SPDX-License-Identifier: MIT
//! Bluetooth page: adapter power and scan, device pairing and connection, and live sync.

pub(crate) mod action;
mod controls;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::bluetooth::{BluetoothBackend, Reading, reading};
use crate::latest::{Begun, Latest};
use crate::layout::Layout;
use crate::pages::common::{PageAction, device_button, message_card, page_header, tab_focus, toggled};
use crate::pages::{SettingsPage, choices};
use crate::theme::Palette;
use action::{Action, Held};
use crowbar_actions::bluetooth::{BluetoothAdapter, BluetoothDevice, BluetoothSnapshot};
use crowbar_actions::{ActionError, ErrorKind};
use crowbar_ui::{TEXT_BODY, TEXT_SECTION, TEXT_SUPPORTING, card, toggle_pill};
use gpui::{Context, Div, FocusHandle, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;
use std::time::Instant;

/// Pure, GPUI-independent state machine for the Bluetooth page.
pub(crate) struct BluetoothPageState {
    pub(crate) async_state: AsyncState<Reading>,
    /// Whether a reading the page did not ask for came while it read or made
    /// a change, so which came last is not known.
    overtaken: bool,
    latest: Latest,
}

/// Puts the devices of `next` in the order `shown` has them, with a new one at
/// the end of its group, so a row moves only when it changes group.
fn keep_order(shown: &[BluetoothDevice], next: &mut BluetoothSnapshot) {
    next.devices.sort_by_key(|device| {
        let place = shown.iter().position(|earlier| earlier.address == device.address);
        (!device.connected, !device.paired, place.unwrap_or(usize::MAX))
    });
}

impl BluetoothPageState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            overtaken: false,
            latest: Latest::default(),
        }
    }

    fn devices(&self) -> &[BluetoothDevice] {
        match self.async_state.value() {
            Some(Ok(snapshot)) => &snapshot.devices,
            _ => &[],
        }
    }

    fn addresses(&self) -> Vec<String> {
        self.devices().iter().map(|device| device.address.clone()).collect()
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        let begun = self.async_state.begin_refresh();
        self.overtaken &= !begun;
        begun
    }

    pub(crate) fn finish_refresh(&mut self, reading: Begun<Reading>) {
        if self.latest.take(reading.at) {
            self.async_state.finish_ready(reading.value);
        } else {
            self.async_state.finish_kept();
        }
    }

    /// Shows a reading the page did not ask for, and keeps an error and a
    /// change under way. Returns false when it shows nothing new. A reading
    /// older than what the page shows is dropped, and the page reads again.
    pub(crate) fn apply_synced(&mut self, reading: Begun<Reading>) -> bool {
        let newest = self.latest.take(reading.at);
        self.overtaken |= self.async_state.is_in_flight() || !newest;
        if !newest {
            return false;
        }
        let mut reading = reading.value;
        if let Ok(next) = &mut reading {
            keep_order(self.devices(), next);
        }
        if self.async_state.value() == Some(&reading) {
            return false;
        }
        if !self.async_state.is_in_flight() && self.async_state.error().is_none() {
            self.async_state.status.clear();
        }
        self.async_state.sync_value(reading);
        true
    }

    /// Whether to read again, once nothing is under way.
    fn take_overtaken(&mut self) -> bool {
        !self.async_state.is_in_flight() && std::mem::take(&mut self.overtaken)
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        let begun = self.async_state.begin_mutation(pending_status);
        self.overtaken &= !begun;
        begun
    }

    pub(crate) fn finish_mutation(
        &mut self,
        result: Result<BluetoothSnapshot, ActionError>,
        done_status: impl Into<String>,
    ) -> Result<(), String> {
        let result = match result {
            Err(error) if error.kind == ErrorKind::Conflict => {
                Err("Bluetooth changed. Choose Refresh and try again.".into())
            }
            result => reading(result),
        };
        match result {
            Ok(mut next) => {
                self.latest.take(Instant::now());
                keep_order(self.devices(), &mut next);
                self.async_state.finish_mutation_ok(Ok(next), done_status);
                Ok(())
            }
            Err(msg) => {
                self.async_state
                    .finish_mutation_err(msg.clone(), "Bluetooth request failed.");
                Err(msg)
            }
        }
    }

    pub(crate) fn compact_notice(&self) -> Option<String> {
        if self.async_state.is_loading() {
            return Some("Reading…".into());
        }
        if self.async_state.busy {
            return Some("Working…".into());
        }
        let Ok(snapshot) = self.async_state.value()? else {
            return Some("Unavailable".into());
        };
        Some(match &snapshot.adapter {
            None => "No adapter".into(),
            Some(adapter) if !adapter.powered => "Bluetooth off".into(),
            Some(adapter) if adapter.scanning => "Scanning…".into(),
            Some(_) => match self.connected() {
                0 => "Bluetooth on".into(),
                count => format!("{count} connected"),
            },
        })
    }

    fn connected(&self) -> usize {
        self.devices().iter().filter(|device| device.connected).count()
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Checking Bluetooth adapters…".into()
        } else if let Some(bt) = self.async_state.value() {
            match bt.as_ref().map(|snapshot| &snapshot.adapter) {
                Ok(Some(adapter)) => {
                    let connected = self.connected();
                    if !adapter.powered {
                        "Bluetooth is off".into()
                    } else if adapter.scanning {
                        "Scanning for nearby devices…".into()
                    } else if connected > 0 {
                        format!("Bluetooth on · {connected} connected")
                    } else {
                        "Bluetooth on · Ready".into()
                    }
                }
                Ok(None) => "No Bluetooth adapter detected".into(),
                Err(_) => "Bluetooth unavailable".into(),
            }
        } else {
            "Bluetooth ready".into()
        }
    }
}

pub(crate) struct BluetoothPage {
    pub(crate) state: BluetoothPageState,
    backend: Arc<dyn BluetoothBackend>,
    scan_focus: FocusHandle,
    power_focus: FocusHandle,
    adapter: Option<BluetoothAdapter>,
    rows: Vec<controls::Row>,
    expanded: Option<FocusHandle>,
    scan: Option<Held>,
    /// Whether the page's own scan has reached its limit and is stopping.
    scan_stopping: bool,
    watch: Option<Box<dyn Send>>,
}

impl BluetoothPage {
    pub(crate) fn new(backend: Arc<dyn BluetoothBackend>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: BluetoothPageState::new(),
            backend,
            scan_focus: tab_focus(cx),
            power_focus: tab_focus(cx),
            adapter: None,
            rows: Vec::new(),
            expanded: None,
            scan: None,
            scan_stopping: false,
            watch: None,
        }
    }

    fn adapter_controls(
        &self,
        adapter: &BluetoothAdapter,
        p: Palette,
        w: &Window,
        cx: &Context<Settings>,
    ) -> (gpui::Stateful<Div>, Div) {
        let enabled = !self.state.async_state.is_in_flight();
        let powered = adapter.powered;
        let scanning = adapter.scanning;
        let name = &adapter.name;
        let details = if adapter.address.is_empty() {
            name.clone()
        } else {
            format!("{name} · {}", adapter.address)
        };
        let switch = choices::control(&self.power_focus, p, w, enabled)
            .role(Role::Switch)
            .aria_label("Bluetooth power")
            .aria_description(details)
            .aria_toggled(toggled(powered))
            .min_h(p.grow(26.))
            .px(px(4.))
            .py_0()
            .gap_1()
            .flex_none()
            .font_weight(p.interface.emphasis())
            .child(if powered { "On" } else { "Off" })
            .child(toggle_pill(powered, p));
        let switch = choices::activate(switch, enabled, cx, move |this, w, cx| {
            w.focus(&this.pages.bluetooth.power_focus, cx);
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            this.pages.bluetooth.mutate_bluetooth(Action::Power(!powered), cx);
        });
        let controls = div()
            .debug_selector(|| "Bluetooth controls".into())
            .id(match (powered, scanning) {
                (false, _) => "bluetooth-off",
                (true, false) => "bluetooth-on",
                (true, true) => "bluetooth-scanning",
            })
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(switch)
            .when(powered, |row| {
                row.child(device_button(
                    PageAction {
                        id: (&self.scan_focus).into(),
                        focus: &self.scan_focus,
                        label: if scanning { "Stop scan" } else { "Scan" }.into(),
                        p,
                        primary: false,
                        enabled,
                    },
                    w,
                    cx,
                    move |this, _, cx| {
                        this.pages.bluetooth.mutate_bluetooth(Action::Discovery(!scanning), cx);
                    },
                ))
            });
        let short = Layout::short(w);
        let address = adapter.address.clone();
        let info = div()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!short && !choices::stacked(w), gpui::Styled::flex_1)
            .child(
                div()
                    .font_weight(p.interface.emphasis())
                    .text_size(p.interface.px(TEXT_SECTION))
                    .child(if short {
                        format!("Adapter · {name}")
                    } else {
                        name.clone()
                    }),
            )
            .when(!adapter.address.is_empty(), |d| {
                d.child(
                    div()
                        .debug_selector(move || address)
                        .font(p.mono.font())
                        .text_color(rgb(p.muted))
                        .text_size(p.mono.px(TEXT_SUPPORTING))
                        .child(adapter.address.clone()),
                )
            });
        (controls, info)
    }
}

fn section(p: Palette, w: &Window) -> Div {
    if Layout::fit(w) == Layout::Compact {
        div()
            .flex()
            .flex_col()
            .min_w_0()
            .line_height(p.interface.line(16.))
            .gap_1()
    } else {
        card(p)
    }
}

fn guidance(p: Palette, w: &Window, title: &'static str, reason: &str) -> Div {
    section(p, w).child(
        div()
            .id("bluetooth-guidance")
            .debug_selector(|| "Bluetooth guidance".into())
            .role(Role::Group)
            .aria_label(title)
            .aria_description(reason.to_owned())
            .flex()
            .flex_col()
            .min_w_0()
            .gap_1()
            .child(
                div()
                    .text_size(p.interface.px(TEXT_SECTION))
                    .font_weight(p.interface.emphasis())
                    .child(title),
            )
            .child(
                div()
                    .text_size(p.interface.px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child(reason.to_owned()),
            ),
    )
}

impl SettingsPage for BluetoothPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        } else {
            self.read_again(cx);
        }
    }

    fn on_leave(&mut self, cx: &mut Context<Settings>) {
        self.expanded = None;
        self.drop_scan(cx);
        self.stop_following(cx);
    }

    fn cancel_escape(&mut self, w: &mut Window, cx: &mut Context<Settings>) -> bool {
        self.collapse(w, cx)
    }

    fn prepare_render(&mut self, _: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        self.prepare_controls(window, fallback, cx);
    }

    fn keep_focus_on_refresh(&self, window: &Window) -> bool {
        self.rows.iter().any(|row| row.focused(window))
    }

    fn refresh(&mut self, cx: &mut Context<Settings>) -> bool {
        if !self.state.begin_refresh() {
            return false;
        }
        cx.notify();
        self.read(cx, |this, reading, cx| {
            match &reading.value {
                Ok(BluetoothSnapshot {
                    adapter: Some(_),
                    devices,
                }) => log::info!(
                    "STUDIO event=bluetooth-loaded state=available devices={}",
                    devices.len()
                ),
                _ => log::info!("STUDIO event=bluetooth-loaded state=unavailable devices=0"),
            }
            let page = &mut this.pages.bluetooth;
            page.state.finish_refresh(reading);
            page.drop_scan_without_power(cx);
            let on_page = this.page == crate::pages::PageId::Bluetooth;
            if page.state.take_overtaken() && on_page {
                page.read_again(cx);
            }
            if on_page && !this.navigation.browsing {
                this.navigation.reveal = true;
            }
            cx.notify();
        });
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

    fn render(&self, p: Palette, window: &Window, cx: &Context<Settings>) -> Div {
        let page = div()
            .flex()
            .flex_col()
            .gap(px(if Layout::short(window) { 4. } else { 16. }))
            .children(page_header(
                "Bluetooth",
                "Choose a device to pair, connect or disconnect.",
                None,
                p,
                window,
            ));

        if self.state.async_state.is_initial_loading() {
            return page.child(message_card(p, "Checking Bluetooth adapters…"));
        }

        let Some(state) = self.state.async_state.value() else {
            return page.child(message_card(p, "Bluetooth state has not loaded yet."));
        };

        let state = state.as_ref().map(|snapshot| &snapshot.adapter);
        match state {
            Ok(None) => page.child(guidance(
                p,
                window,
                "No Bluetooth adapter",
                "Connect an adapter to use Bluetooth.",
            )),
            Err(reason) => page.child(guidance(p, window, "Bluetooth unavailable", reason)),
            Ok(Some(adapter)) => {
                let (controls, info) = self.adapter_controls(adapter, p, window, cx);
                let devices = self.devices_card(adapter, p, window, cx);
                if Layout::short(window) {
                    return page.child(controls).child(devices).child(info);
                }
                let stacked = choices::stacked(window);
                let content = div()
                    .flex()
                    .gap_1()
                    .min_w_0()
                    .when(stacked, gpui::Styled::flex_col)
                    .when(!stacked, |d| d.flex_row_reverse().items_start().gap_4())
                    .child(controls)
                    .child(info);
                page.child(section(p, window).child(content)).child(devices)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn device(last: u8, paired: bool, connected: bool) -> BluetoothDevice {
        BluetoothDevice {
            address: format!("02:00:00:00:00:{last:02X}"),
            name: format!("Device {last}"),
            icon: None,
            paired,
            trusted: false,
            connected,
            signal_dbm: None,
            battery_percent: None,
        }
    }

    fn snapshot(powered: bool, devices: Vec<BluetoothDevice>) -> BluetoothSnapshot {
        BluetoothSnapshot {
            adapter: Some(BluetoothAdapter {
                name: "Desk".into(),
                address: "02:00:00:00:00:02".into(),
                powered,
                scanning: false,
            }),
            devices,
        }
    }

    fn now(value: Reading) -> Begun<Reading> {
        Begun::read(|| value)
    }

    fn loaded(first: BluetoothSnapshot) -> BluetoothPageState {
        let mut state = BluetoothPageState::new();
        assert!(state.begin_refresh());
        state.finish_refresh(now(reading(Ok(first))));
        state
    }

    #[test]
    fn bluetooth_state_tracks_power_connect_and_error_recovery() {
        let mut state = BluetoothPageState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_mutation("Blocked while refreshing"));
        state.finish_refresh(now(Ok(snapshot(false, Vec::new()))));
        assert_eq!(state.footer_status(), "Bluetooth is off");

        assert!(state.begin_mutation("Turning Bluetooth on…"));
        assert!(!state.begin_mutation("Concurrent op"));
        let on = snapshot(true, vec![device(1, true, false)]);
        assert!(state.finish_mutation(Ok(on), "").is_ok());
        assert_eq!(state.footer_status(), "Bluetooth on · Ready");

        for (error, said) in [
            (ActionError::io("Pairing timed out"), "Pairing timed out"),
            (
                ActionError::conflict("Run 'crowbar bluetooth get'."),
                "Bluetooth changed. Choose Refresh and try again.",
            ),
        ] {
            assert!(state.begin_mutation("Pairing…"));
            assert!(state.finish_mutation(Err(error), "Paired.").is_err());
            assert_eq!(state.async_state.error(), Some(said));
            assert_eq!(state.footer_status(), "Bluetooth request failed.");
        }

        assert!(state.begin_mutation("Connecting…"));
        let connected = snapshot(true, vec![device(1, true, true)]);
        assert!(state.finish_mutation(Ok(connected), "Connected.").is_ok());
        assert_eq!(state.footer_status(), "Connected.");
        assert_eq!(state.async_state.error(), None);
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Bluetooth on · 1 connected");
    }

    #[test]
    fn a_row_moves_only_when_it_changes_group_and_a_new_device_goes_last_in_its_own() {
        let mut state = loaded(snapshot(
            true,
            vec![device(1, true, false), device(2, false, false), device(3, false, false)],
        ));
        let mut order = |devices: Vec<BluetoothDevice>| {
            let changed = state.apply_synced(now(reading(Ok(snapshot(true, devices)))));
            let last = state.addresses().iter().map(|a| a[16..].to_owned()).collect::<String>();
            (changed, last)
        };
        let same = vec![device(3, false, false), device(2, false, false), device(1, true, false)];
        assert_eq!(order(same), (false, "123".into()));
        let mut found = vec![device(5, false, false), device(4, false, false)];
        found.extend([device(3, false, false), device(2, false, false), device(1, true, false)]);
        assert_eq!(order(found.clone()), (true, "12354".into()));
        found[2] = device(3, true, true);
        assert_eq!(order(found), (true, "31254".into()));
    }

    #[test]
    fn a_reading_from_elsewhere_keeps_an_error_and_a_change_under_way() {
        let mut state = loaded(snapshot(true, Vec::new()));
        assert!(state.begin_mutation("Pairing…"));
        assert!(state.apply_synced(now(Ok(snapshot(true, vec![device(1, false, false)])))));
        assert!(state.async_state.busy);
        assert_eq!(state.footer_status(), "Pairing…");
        assert!(
            state
                .finish_mutation(Err(ActionError::io("Timed out.")), "Paired.")
                .is_err()
        );
        assert!(state.take_overtaken());
        assert!(state.apply_synced(now(Err("Bluetooth stopped.".into()))));
        assert_eq!(state.async_state.error(), Some("Timed out."));
        assert_eq!(state.compact_notice().as_deref(), Some("Unavailable"));
        assert!(!state.take_overtaken());
        assert!(state.begin_mutation("Turning Bluetooth on…"));
        assert!(!state.apply_synced(now(Err("Bluetooth stopped.".into()))));
        assert!(state.finish_mutation(Ok(snapshot(true, Vec::new())), "Done.").is_ok());
        assert!(state.take_overtaken());
        assert!(state.apply_synced(now(Ok(snapshot(false, Vec::new())))));
        assert_eq!(state.footer_status(), "Bluetooth is off");
    }

    #[test]
    fn an_older_reading_never_replaces_a_newer_one_and_is_followed_by_another() {
        let start = Instant::now();
        let begun = |after: u64, powered| Begun {
            at: start + Duration::from_secs(after),
            value: Ok(snapshot(powered, Vec::new())),
        };
        let mut state = BluetoothPageState::new();
        assert!(state.begin_refresh());
        assert!(state.apply_synced(begun(2, true)));
        assert!(!state.take_overtaken(), "nothing is read while the page is reading");
        state.finish_refresh(begun(1, false));
        assert_eq!(state.async_state.value(), Some(&begun(2, true).value));
        assert!(state.take_overtaken());

        assert!(!state.apply_synced(begun(1, false)));
        assert_eq!(state.async_state.value(), Some(&begun(2, true).value));
        assert!(state.take_overtaken());
        assert!(!state.take_overtaken());
        assert!(state.apply_synced(begun(3, false)));
        assert!(!state.take_overtaken());
    }
}
