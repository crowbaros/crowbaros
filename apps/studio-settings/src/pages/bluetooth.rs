// SPDX-License-Identifier: MIT
//! Bluetooth page: adapter power/discovery and device pairing/connection via `BluetoothBackend`.

mod action;
mod controls;

use crate::Settings;
use crate::async_state::AsyncState;
use crate::bluetooth::{BluetoothAdapter, BluetoothBackend, BluetoothError, BluetoothState};
use crate::layout::Layout;
use crate::pages::common::{PageAction, device_button, message_card, page_header, tab_focus, toggled};
use crate::pages::{SettingsPage, choices};
use crate::theme::Palette;
use action::Action;
use crowbar_ui::{FONT_MONO, TEXT_BODY, TEXT_SECTION, TEXT_SUPPORTING, card, toggle_pill};
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

/// Pure, GPUI-independent state machine for the Bluetooth page.
pub(crate) struct BluetoothPageState {
    pub(crate) async_state: AsyncState<BluetoothState>,
    completed: Option<&'static str>,
}

impl BluetoothPageState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
            completed: None,
        }
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, state: BluetoothState) {
        self.completed = None;
        self.async_state.finish_ready(state);
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        self.async_state.begin_mutation(pending_status)
    }

    pub(crate) fn finish_mutation(
        &mut self,
        result: Result<BluetoothState, BluetoothError>,
        done_status: impl Into<String>,
        notice: &'static str,
    ) -> Result<(), String> {
        match result {
            Ok(state) => {
                self.completed = Some(notice);
                self.async_state.finish_mutation_ok(state, done_status);
                Ok(())
            }
            Err(err) => {
                self.completed = None;
                let msg = err.message().to_string();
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
        if !self.async_state.status.is_empty() {
            return self.completed.map(str::to_owned);
        }
        Some(match self.async_state.value()? {
            BluetoothState::NoAdapter => "No adapter".into(),
            BluetoothState::Unavailable(_) => "Unavailable".into(),
            BluetoothState::Available { adapter, .. } if !adapter.powered => "Bluetooth off".into(),
            BluetoothState::Available { adapter, .. } if adapter.discovering => "Scanning…".into(),
            BluetoothState::Available { devices, .. } => match devices.iter().filter(|d| d.connected).count() {
                0 => "Bluetooth on".into(),
                count => format!("{count} connected"),
            },
        })
    }

    pub(crate) fn footer_status(&self) -> String {
        if !self.async_state.status.is_empty() {
            self.async_state.status.clone()
        } else if self.async_state.is_loading() {
            "Checking Bluetooth adapters…".into()
        } else if let Some(bt) = self.async_state.value() {
            match bt {
                BluetoothState::Available { adapter, devices } => {
                    let connected = devices.iter().filter(|d| d.connected).count();
                    if !adapter.powered {
                        "Bluetooth is off".into()
                    } else if adapter.discovering {
                        "Scanning for nearby devices.".into()
                    } else if connected > 0 {
                        format!("Bluetooth on · {connected} connected")
                    } else {
                        "Bluetooth on · Ready".into()
                    }
                }
                BluetoothState::NoAdapter => "No Bluetooth adapter detected".into(),
                BluetoothState::Unavailable(_) => "Bluetooth unavailable".into(),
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
        }
    }

    fn adapter_controls(
        &self,
        adapter: &BluetoothAdapter,
        p: Palette,
        w: &Window,
        cx: &Context<Settings>,
    ) -> (Div, Div) {
        let enabled = !self.state.async_state.is_in_flight();
        let powered = adapter.powered;
        let scanning = adapter.discovering;
        let name = if adapter.alias.trim().is_empty() {
            &adapter.name
        } else {
            &adapter.alias
        };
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
            .min_h(px(26.))
            .px(px(4.))
            .py_0()
            .gap_1()
            .flex_none()
            .font_weight(FontWeight::SEMIBOLD)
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
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(TEXT_SECTION))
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
                        .font_family(FONT_MONO)
                        .text_color(rgb(p.muted))
                        .text_size(px(TEXT_SUPPORTING))
                        .child(adapter.address.clone()),
                )
            });
        (controls, info)
    }
}

fn section(p: Palette, w: &Window) -> Div {
    if Layout::fit(w) == Layout::Compact {
        div().flex().flex_col().min_w_0().line_height(px(16.)).gap_1()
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
                    .text_size(px(TEXT_SECTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(title),
            )
            .child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child(reason.to_owned()),
            ),
    )
}

impl SettingsPage for BluetoothPage {
    fn on_enter(&mut self, cx: &mut Context<Settings>) {
        if self.state.async_state.is_idle() {
            self.refresh(cx);
        }
    }

    fn on_leave(&mut self, _: &mut Context<Settings>) {
        self.expanded = None;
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
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx.background_executor().spawn(async move { backend.fetch() });
        cx.spawn(async move |this, cx| {
            let bt_state = task.await;
            let _ = this.update(cx, |this, cx| {
                match &bt_state {
                    BluetoothState::Available { devices, .. } => {
                        log::info!(
                            "STUDIO event=bluetooth-loaded state=available devices={}",
                            devices.len()
                        );
                    }
                    BluetoothState::NoAdapter | BluetoothState::Unavailable(_) => {
                        log::info!("STUDIO event=bluetooth-loaded state=unavailable devices=0");
                    }
                }
                this.pages.bluetooth.state.finish_refresh(bt_state);
                if this.page == crate::pages::PageId::Bluetooth && !this.navigation.browsing {
                    this.navigation.reveal = true;
                }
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

        match state {
            BluetoothState::NoAdapter => page.child(guidance(
                p,
                window,
                "No Bluetooth adapter",
                "Connect an adapter, then choose Refresh.",
            )),
            BluetoothState::Unavailable(reason) => page.child(guidance(p, window, "Bluetooth unavailable", reason)),
            BluetoothState::Available { adapter, .. } => {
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
    use crate::bluetooth::BluetoothDevice;
    use std::sync::Mutex;

    struct FakeBluetooth {
        state: Mutex<BluetoothState>,
    }

    impl BluetoothBackend for FakeBluetooth {
        fn fetch(&self) -> BluetoothState {
            self.state.lock().unwrap().clone()
        }

        fn set_powered(&self, _: &str, powered: bool) -> Result<(), BluetoothError> {
            let mut s = self.state.lock().unwrap();
            if let BluetoothState::Available { adapter, .. } = &mut *s {
                adapter.powered = powered;
            }
            Ok(())
        }

        fn set_discovery(&self, _: &str, discover: bool) -> Result<(), BluetoothError> {
            let mut s = self.state.lock().unwrap();
            if let BluetoothState::Available { adapter, .. } = &mut *s {
                adapter.discovering = discover;
            }
            Ok(())
        }

        fn pair(&self, _: &str) -> Result<(), BluetoothError> {
            Err(BluetoothError::Failed("Pairing timed out".into()))
        }

        fn connect(&self, path: &str) -> Result<(), BluetoothError> {
            let mut s = self.state.lock().unwrap();
            if let BluetoothState::Available { devices, .. } = &mut *s
                && let Some(d) = devices.iter_mut().find(|d| d.path == path)
            {
                d.connected = true;
            }
            Ok(())
        }

        fn disconnect(&self, _: &str) -> Result<(), BluetoothError> {
            Ok(())
        }

        fn forget(&self, _: &str, _: &str) -> Result<(), BluetoothError> {
            Ok(())
        }
    }

    #[test]
    fn bluetooth_state_tracks_power_connect_and_error_recovery() {
        let bt = FakeBluetooth {
            state: Mutex::new(BluetoothState::Available {
                adapter: BluetoothAdapter {
                    path: "/org/bluez/hci0".into(),
                    name: "hci0".into(),
                    alias: "CrowbarOS".into(),
                    address: "10:20:30:40:50:60".into(),
                    powered: false,
                    discovering: false,
                },
                devices: vec![BluetoothDevice {
                    path: "/org/bluez/hci0/dev_1".into(),
                    adapter_path: "/org/bluez/hci0".into(),
                    address: "AA:BB:CC:DD:EE:FF".into(),
                    name: "Studio Headphones".into(),
                    icon: None,
                    paired: false,
                    trusted: true,
                    connected: false,
                    rssi: Some(-50),
                    battery_percentage: Some(90),
                }],
            }),
        };

        let mut state = BluetoothPageState::new();
        assert!(state.begin_refresh());
        assert!(!state.begin_mutation("Blocked while refreshing"));
        state.finish_refresh(bt.fetch());
        assert_eq!(state.footer_status(), "Bluetooth is off");

        assert!(state.begin_mutation("Turning Bluetooth on…"));
        assert!(!state.begin_mutation("Concurrent op"));
        let BluetoothState::Available {
            mut adapter,
            mut devices,
        } = bt.fetch()
        else {
            unreachable!()
        };
        let res = Action::Power(true).run(&bt, &adapter);
        adapter.powered = true;
        assert!(
            state
                .finish_mutation(res, "Bluetooth turned on.", "Bluetooth on")
                .is_ok()
        );
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Bluetooth on · Ready");

        assert!(state.begin_mutation("Pairing…"));
        let mut device = devices.remove(0);
        let pair_res = Action::Pair(device.clone()).run(&bt, &adapter);
        assert!(state.finish_mutation(pair_res, "Paired.", "Paired").is_err());
        assert_eq!(state.async_state.error(), Some("Pairing timed out"));

        assert!(state.begin_mutation("Connecting…"));
        device.paired = true;
        *bt.state.lock().unwrap() = BluetoothState::Available {
            adapter: adapter.clone(),
            devices: vec![device.clone()],
        };
        let conn_res = Action::Connect(device).run(&bt, &adapter);
        assert!(state.finish_mutation(conn_res, "Connected.", "Connected").is_ok());
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Bluetooth on · 1 connected");
    }
}
