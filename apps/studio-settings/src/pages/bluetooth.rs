// SPDX-License-Identifier: MIT
//! Bluetooth page: adapter power/discovery and device pairing/connection via `BluetoothBackend`.

use crate::Settings;
use crate::async_state::AsyncState;
use crate::bluetooth::{BluetoothAdapter, BluetoothBackend, BluetoothDevice, BluetoothError, BluetoothState};
use crate::layout::Layout;
use crate::pages::common::{PageAction, device_button, message_card, page_header, tab_focus, toggled};
use crate::pages::{SettingsPage, choices};
use crate::theme::Palette;
use crowbar_ui::{
    FONT_MONO, TEXT_BODY, TEXT_LABEL, TEXT_SECTION, TEXT_SUPPORTING, TEXT_TECHNICAL, action_chip, badge, card, divider,
    section_header, toggle_pill,
};
use gpui::{Context, Div, FocusHandle, FontWeight, Role, Window, div, prelude::*, px, rgb};
use std::sync::Arc;

/// Pure, GPUI-independent state machine for the Bluetooth page.
pub(crate) struct BluetoothPageState {
    pub(crate) async_state: AsyncState<BluetoothState>,
}

impl BluetoothPageState {
    pub(crate) fn new() -> Self {
        Self {
            async_state: AsyncState::new(),
        }
    }

    pub(crate) fn begin_refresh(&mut self) -> bool {
        self.async_state.begin_refresh()
    }

    pub(crate) fn finish_refresh(&mut self, state: BluetoothState) {
        self.async_state.finish_ready(state);
    }

    pub(crate) fn begin_mutation(&mut self, pending_status: impl Into<String>) -> bool {
        self.async_state.begin_mutation(pending_status)
    }

    pub(crate) fn finish_mutation(
        &mut self,
        result: Result<BluetoothState, BluetoothError>,
        done_status: impl Into<String>,
    ) -> Result<(), String> {
        match result {
            Ok(state) => {
                self.async_state.finish_mutation_ok(state, done_status);
                Ok(())
            }
            Err(err) => {
                let msg = err.message().to_string();
                self.async_state
                    .finish_mutation_err(msg.clone(), "Bluetooth request failed.");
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

        Some(match self.async_state.value()? {
            BluetoothState::NoAdapter => "No adapter",
            BluetoothState::Unavailable(_) => "Unavailable",
            BluetoothState::Available { adapter, .. } if !adapter.powered => "Bluetooth off",
            BluetoothState::Available { adapter, .. } if adapter.discovering => "Scanning…",
            BluetoothState::Available { devices, .. } if devices.iter().any(|d| d.connected) => "Connected",
            BluetoothState::Available { .. } => "Bluetooth on",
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
}

fn run_bluetooth_mutation(
    backend: &dyn BluetoothBackend,
    action: impl FnOnce(&dyn BluetoothBackend) -> Result<(), BluetoothError>,
) -> Result<BluetoothState, BluetoothError> {
    action(backend)?;
    Ok(backend.fetch())
}

impl BluetoothPage {
    pub(crate) fn new(backend: Arc<dyn BluetoothBackend>, cx: &mut Context<Settings>) -> Self {
        Self {
            state: BluetoothPageState::new(),
            backend,
            scan_focus: tab_focus(cx),
            power_focus: tab_focus(cx),
        }
    }

    fn mutate_bluetooth(
        &mut self,
        op: &'static str,
        pending_status: impl Into<String>,
        done_status: impl Into<String>,
        action: impl FnOnce(&dyn BluetoothBackend) -> Result<(), BluetoothError> + Send + 'static,
        cx: &mut Context<Settings>,
    ) {
        if !self.state.begin_mutation(pending_status) {
            return;
        }
        let done_status = done_status.into();
        let backend = Arc::clone(&self.backend);
        cx.notify();
        let task = cx
            .background_executor()
            .spawn(async move { run_bluetooth_mutation(backend.as_ref(), action) });
        cx.spawn(async move |this, cx| {
            let result = task.await;
            let _ = this.update(cx, |this, cx| {
                match this.pages.bluetooth.state.finish_mutation(result, done_status) {
                    Ok(()) => log::info!("STUDIO event=bluetooth-updated op={op}"),
                    Err(msg) => log::warn!("STUDIO event=bluetooth-update-failed op={op} {msg}"),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn adapter_card(&self, adapter: &BluetoothAdapter, p: Palette, w: &Window, cx: &Context<Settings>) -> Div {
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
        let power_path = adapter.path.clone();
        let switch = choices::activate(switch, enabled, cx, move |this, w, cx| {
            w.focus(&this.pages.bluetooth.power_focus, cx);
            this.navigation.browsing = false;
            this.navigation.reveal = true;
            let path = power_path.clone();
            this.pages.bluetooth.mutate_bluetooth(
                if powered { "power-off" } else { "power-on" },
                if powered {
                    "Turning Bluetooth off…"
                } else {
                    "Turning Bluetooth on…"
                },
                if powered {
                    "Bluetooth turned off."
                } else {
                    "Bluetooth turned on."
                },
                move |b| b.set_powered(&path, !powered),
                cx,
            );
        });
        let controls = div()
            .debug_selector(|| "Bluetooth controls".into())
            .flex()
            .items_center()
            .gap_2()
            .flex_none()
            .child(switch)
            .when(powered, |row| {
                let scan_path = adapter.path.clone();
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
                        let path = scan_path.clone();
                        this.pages.bluetooth.mutate_bluetooth(
                            if scanning { "stop-discovery" } else { "start-discovery" },
                            if scanning {
                                "Stopping Bluetooth scan…"
                            } else {
                                "Scanning for Bluetooth devices…"
                            },
                            if scanning {
                                "Bluetooth scan stopped."
                            } else {
                                "Scanning for nearby devices."
                            },
                            move |b| b.set_discovery(&path, !scanning),
                            cx,
                        );
                    },
                ))
            });
        let stacked = choices::stacked(w);
        let info = div()
            .flex()
            .flex_col()
            .min_w_0()
            .when(!stacked, gpui::Styled::flex_1)
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(TEXT_SECTION))
                    .child(name.clone()),
            )
            .when(!adapter.address.is_empty(), |d| {
                d.child(
                    div()
                        .font_family(FONT_MONO)
                        .text_color(rgb(p.muted))
                        .text_size(px(TEXT_SUPPORTING))
                        .child(adapter.address.clone()),
                )
            });
        let content = div()
            .flex()
            .gap_1()
            .min_w_0()
            .when(stacked, gpui::Styled::flex_col)
            .when(!stacked, |d| d.flex_row_reverse().items_start().gap_4())
            .child(controls)
            .child(info);
        section(p, w).child(content)
    }

    fn devices_card(
        &self,
        adapter: &BluetoothAdapter,
        devices: &[BluetoothDevice],
        p: Palette,
        cx: &Context<Settings>,
    ) -> Div {
        let mut dev_card = card(p).child(section_header(
            "Devices",
            Some(if adapter.discovering {
                "Scanning for nearby Bluetooth devices…"
            } else {
                "Paired and recently discovered devices."
            }),
            p,
        ));

        if devices.is_empty() {
            return dev_card.child(
                div()
                    .text_size(px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child(if adapter.powered {
                        "No Bluetooth devices found yet. Click Scan to discover nearby accessories."
                    } else {
                        "Turn on Bluetooth to see paired devices and scan for new ones."
                    }),
            );
        }

        for (i, device) in devices.iter().enumerate() {
            let dev_path = device.path.clone();
            let adapter_path = adapter.path.clone();
            let dev_name = device.name.clone();
            let dev_name_forget = device.name.clone();
            let dev_path_forget = device.path.clone();

            dev_card = dev_card.child(divider(p)).child(
                div()
                    .py_2()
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
                                            .child(device.name.clone()),
                                    )
                                    .child(badge(device.status_label(), p, device.connected))
                                    .when_some(device.battery_percentage, |d, pct| {
                                        d.child(badge(format!("{pct}%"), p, false))
                                    }),
                            )
                            .child(
                                div()
                                    .font_family(FONT_MONO)
                                    .text_size(px(TEXT_TECHNICAL))
                                    .text_color(rgb(p.muted))
                                    .child(device.address.clone()),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(device.paired, |d| {
                                d.child(
                                    action_chip(("bt-forget", i), "Forget", p, false)
                                        .aria_label(format!("Forget {}", device.name))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            let ap = adapter_path.clone();
                                            let dp = dev_path_forget.clone();
                                            let name = dev_name_forget.clone();
                                            this.pages.bluetooth.mutate_bluetooth(
                                                "forget",
                                                format!("Forgetting {name}…"),
                                                format!("Forgot {name}."),
                                                move |b| b.forget(&ap, &dp),
                                                cx,
                                            );
                                        })),
                                )
                            })
                            .child(if device.connected {
                                action_chip(("bt-disconnect", i), "Disconnect", p, false)
                                    .aria_label(format!("Disconnect {}", device.name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let dp = dev_path.clone();
                                        let name = dev_name.clone();
                                        this.pages.bluetooth.mutate_bluetooth(
                                            "disconnect",
                                            format!("Disconnecting {name}…"),
                                            format!("Disconnected {name}."),
                                            move |b| b.disconnect(&dp),
                                            cx,
                                        );
                                    }))
                            } else if device.paired {
                                action_chip(("bt-connect", i), "Connect", p, true)
                                    .aria_label(format!("Connect to {}", device.name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let dp = dev_path.clone();
                                        let name = dev_name.clone();
                                        this.pages.bluetooth.mutate_bluetooth(
                                            "connect",
                                            format!("Connecting to {name}…"),
                                            format!("Connected to {name}."),
                                            move |b| b.connect(&dp),
                                            cx,
                                        );
                                    }))
                            } else {
                                action_chip(("bt-pair", i), "Pair", p, true)
                                    .aria_label(format!("Pair with {}", device.name))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        let dp = dev_path.clone();
                                        let name = dev_name.clone();
                                        this.pages.bluetooth.mutate_bluetooth(
                                            "pair",
                                            format!("Pairing with {name}…"),
                                            format!("Paired with {name}."),
                                            move |b| b.pair(&dp),
                                            cx,
                                        );
                                    }))
                            }),
                    ),
            );
        }

        dev_card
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

    fn prepare_render(&mut self, _: Palette, window: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        if !matches!(self.state.async_state.value(), Some(BluetoothState::Available { .. }))
            && (self.scan_focus.is_focused(window) || self.power_focus.is_focused(window))
            || (self.scan_focus.is_focused(window)
                && matches!(self.state.async_state.value(),Some(BluetoothState::Available {adapter,..}) if !adapter.powered))
        {
            window.focus(fallback, cx);
        }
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
        let page = div().flex().flex_col().gap_5().children(page_header(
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
            BluetoothState::Available { adapter, devices } => page
                .child(self.adapter_card(adapter, p, window, cx))
                .child(self.devices_card(adapter, devices, p, cx)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
                    paired: true,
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
        let res = run_bluetooth_mutation(&bt, |b| b.set_powered("/org/bluez/hci0", true));
        assert!(state.finish_mutation(res, "Bluetooth turned on.").is_ok());
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Bluetooth on · Ready");

        assert!(state.begin_mutation("Pairing…"));
        let pair_res = run_bluetooth_mutation(&bt, |b| b.pair("/org/bluez/hci0/dev_1"));
        assert!(state.finish_mutation(pair_res, "Paired.").is_err());
        assert_eq!(state.async_state.error(), Some("Pairing timed out"));

        assert!(state.begin_mutation("Connecting…"));
        let conn_res = run_bluetooth_mutation(&bt, |b| b.connect("/org/bluez/hci0/dev_1"));
        assert!(state.finish_mutation(conn_res, "Connected.").is_ok());
        state.async_state.status.clear();
        assert_eq!(state.footer_status(), "Bluetooth on · 1 connected");
    }
}
