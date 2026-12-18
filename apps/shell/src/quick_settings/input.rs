// SPDX-License-Identifier: MIT
use super::{Change, Control, DeviceRead, DeviceRequest, Level, QuickSettingsPopover};
use crate::{
    events::Event,
    launcher_client::LauncherClient,
    model::{Model, Popover, activate_app},
    quick_status::{
        AudioQuickState, BluetoothQuickState, BrightnessState, OsdKind, QuickStatus, TransferQuickState, WifiQuickState,
    },
};
use crowbar_actions::power::PowerAct;
use crowbar_protocol::launcher::power_word;
use gpui::*;

enum Update {
    All(QuickStatus),
    Audio(AudioQuickState, OsdKind),
    Brightness(BrightnessState),
    Wifi(WifiQuickState),
    Bluetooth(BluetoothQuickState),
    Transfer(TransferQuickState),
}

impl DeviceRequest {
    fn apply(self, launcher: &LauncherClient) -> Result<Update, String> {
        match self {
            Self::Read => {
                let status = launcher.quick_status()?;
                let transfer = launcher.transfer_status().unwrap_or_default();
                Ok(Update::All(status.with_transfer(transfer)))
            }
            Self::ReadTransfer => Ok(Update::Transfer(launcher.transfer_status().unwrap_or_default())),
            Self::Set(change) => change.apply(launcher),
            Self::Step(Level::Volume, delta) => launcher
                .step_volume(delta)
                .map(|audio| Update::Audio(audio, OsdKind::Volume)),
            Self::Step(Level::Brightness, delta) => launcher.step_brightness(delta).map(Update::Brightness),
        }
    }

    fn superseded_by(self, next: Option<Self>) -> bool {
        matches!((self, next), (Self::Set(Change::Level(a,_)), Some(Self::Set(Change::Level(b,_)))) if a==b)
    }
}

impl Change {
    fn apply(self, launcher: &LauncherClient) -> Result<Update, String> {
        match self {
            Self::Level(Level::Volume, percent) => launcher
                .set_volume(percent)
                .map(|audio| Update::Audio(audio, OsdKind::Volume)),
            Self::Level(Level::Brightness, percent) => launcher.set_brightness(percent).map(Update::Brightness),
            Self::Mute => launcher
                .toggle_mute()
                .map(|audio| Update::Audio(audio, OsdKind::Volume)),
            Self::Microphone => launcher
                .toggle_mic_mute()
                .map(|audio| Update::Audio(audio, OsdKind::Microphone)),
            Self::Wifi(on) => launcher.set_wifi_power(on).map(Update::Wifi),
            Self::Bluetooth(on) => launcher.set_bluetooth_power(on).map(Update::Bluetooth),
            Self::Transfer(on) => launcher.set_transfer_discoverable(on).map(Update::Transfer),
        }
    }

    pub(super) fn control(self) -> Control {
        match self {
            Self::Level(level, _) => Control::Level(level),
            Self::Mute => Control::Mute,
            Self::Microphone => Control::Microphone,
            Self::Wifi(_) => Control::Wifi,
            Self::Bluetooth(_) => Control::Bluetooth,
            Self::Transfer(_) => Control::Transfer,
        }
    }
}

impl Update {
    fn publish(self, status: &mut QuickStatus) -> Option<Event> {
        match self {
            Self::All(current) => {
                *status = current;
                None
            }
            Self::Audio(audio, kind) => {
                let percent = audio.volume;
                let muted = if kind == OsdKind::Microphone {
                    audio.mic_muted
                } else {
                    audio.muted
                };
                status.audio = audio;
                Some(Event::Osd { kind, percent, muted })
            }
            Self::Brightness(value) => {
                let percent = value.percent;
                status.brightness = value;
                Some(Event::Osd {
                    kind: OsdKind::Brightness,
                    percent,
                    muted: false,
                })
            }
            Self::Wifi(wifi) => {
                status.wifi = wifi;
                None
            }
            Self::Bluetooth(bluetooth) => {
                status.bluetooth = bluetooth;
                None
            }
            Self::Transfer(transfer) => {
                status.transfer = transfer;
                None
            }
        }
    }
}

pub(super) fn watch_transfer(cx: &mut Context<QuickSettingsPopover>) {
    cx.spawn(async move |this, cx| {
        loop {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            if this
                .update(cx, |panel, cx| dispatch(&panel.model, DeviceRequest::ReadTransfer, cx))
                .is_err()
            {
                break;
            }
        }
    })
    .detach();
}

pub(super) fn dispatch(model: &Entity<Model>, mut request: DeviceRequest, cx: &mut App) {
    if !model.update(cx, |m, _| m.quick_requests.enqueue(request)) {
        return;
    }
    let model = model.clone();
    let launcher = model.read(cx).launcher_client.clone();
    cx.spawn(async move |cx| {
        loop {
            let client = launcher.clone();
            let result = cx
                .background_executor()
                .spawn(async move { request.apply(&client) })
                .await;
            let next = cx.update(|cx| {
                let failed = result.is_err();
                if request == DeviceRequest::ReadTransfer
                    && matches!(&result, Ok(Update::Transfer(value)) if *value == model.read(cx).quick_status.transfer)
                {
                    return model.update(cx, |m, _| m.quick_requests.advance());
                }
                let next = model.update(cx, |m, _| {
                    let next = m.quick_requests.advance();
                    if let Ok(update) = result
                        && let Some(event) = update.publish(&mut m.quick_status)
                        && !request.superseded_by(next)
                    {
                        let _ = m.tx.send(event);
                    }
                    next
                });
                if let Some(handle) = model.read(cx).popover::<QuickSettingsPopover>() {
                    let _ = handle.update(cx, |panel, _, cx| {
                        if request == DeviceRequest::Read && !model.read(cx).quick_requests.reading() {
                            panel.devices = if failed {
                                DeviceRead::Failed
                            } else {
                                log::info!("SHELL quick-settings devices=ready");
                                DeviceRead::Ready
                            };
                            panel.error = None;
                        }
                        if failed
                            && let DeviceRequest::Set(change) = request
                            && !request.superseded_by(next)
                        {
                            panel.error = Some(change);
                        }
                        panel.reveal |= request != DeviceRequest::ReadTransfer;
                        cx.notify();
                    });
                }
                next
            });
            let Some(next) = next else { break };
            request = next;
        }
    })
    .detach();
}

impl QuickSettingsPopover {
    pub(super) fn change(&mut self, request: Change, cx: &mut Context<Self>) {
        if self.devices != DeviceRead::Ready || self.disabled(request.control(), cx) {
            return;
        }
        self.error = None;
        dispatch(&self.model, DeviceRequest::Set(request), cx);
        cx.notify();
    }

    pub(super) fn switch_page(&mut self, power: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        self.power = power;
        let first = if power { Control::Back } else { Control::Power };
        self.reveal = true;
        window.focus(&self.controls.handle(first, cx), cx);
        cx.notify();
    }

    pub(super) fn activate(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let status = &model.read(cx).quick_status;
        if !self.order(status).contains(&control) || self.drag.is_some() || self.scroll.dragging() {
            return;
        }
        match control {
            Control::Mute => self.change(Change::Mute, cx),
            Control::Microphone => self.change(Change::Microphone, cx),
            Control::Wifi => self.change(Change::Wifi(!status.wifi.powered), cx),
            Control::Bluetooth => self.change(Change::Bluetooth(!status.bluetooth.powered), cx),
            Control::Transfer => self.change(Change::Transfer(!status.transfer.discoverable), cx),
            Control::Settings => {
                self.close(window, cx);
                activate_app(&model, "com.crowbaros.StudioSettings.desktop", cx);
            }
            Control::Lock => {
                let compositor = model.read(cx).compositor.clone();
                self.close(window, cx);
                compositor.lock(true);
            }
            Control::Power => self.switch_page(true, window, cx),
            Control::Back => self.switch_page(false, window, cx),
            Control::Suspend | Control::Reboot | Control::Off => {
                let action = match control {
                    Control::Suspend => PowerAct::Sleep,
                    Control::Reboot => PowerAct::Restart,
                    _ => PowerAct::Off,
                };
                let launcher = model.read(cx).launcher_client.clone();
                self.close(window, cx);
                std::thread::spawn(move || {
                    if let Err(e) = launcher.power_action(action) {
                        log::warn!("SHELL power action={} failed: {e}", power_word(action));
                    }
                });
            }
            Control::Level(_) => {}
        }
    }

    pub(super) fn key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.control
            || mods.platform
            || mods.alt
            || mods.function
            || (mods.shift && key.key != "tab")
            || self.drag.is_some()
            || self.scroll.dragging()
        {
            return;
        }
        let status = &self.model.read(cx).quick_status;
        let order = self.order(status);
        let focused = order
            .iter()
            .position(|id| self.controls.get(id).is_some_and(|h| h.is_focused(window)));
        if let Some(Control::Level(level)) = focused.map(|index| order[index]) {
            let current = self.percent(level, status, cx);
            let value = match key.key.as_str() {
                "left" | "down" => Some(current.saturating_sub(5).max(level.minimum())),
                "right" | "up" => Some((current + 5).min(100)),
                "home" => Some(level.minimum()),
                "end" => Some(100),
                _ => None,
            };
            if let Some(value) = value {
                cx.stop_propagation();
                if value != current {
                    self.change(Change::Level(level, value), cx);
                }
                return;
            }
        }
        let count = order.len();
        let next = match (key.key.as_str(), mods.shift) {
            ("tab", true) | ("up", _) => (focused.unwrap_or(0) + count - 1) % count,
            ("tab" | "down", _) => focused.map_or(0, |ix| (ix + 1) % count),
            ("home", _) => 0,
            ("end", _) => count - 1,
            _ => return,
        };
        let backwards = matches!((key.key.as_str(), mods.shift), ("tab", true) | ("up" | "end", _));
        let step = if backwards { count - 1 } else { 1 };
        let Some(target) = (0..count)
            .map(|i| order[(next + i * step) % count])
            .find(|item| !self.disabled(*item, cx))
        else {
            return;
        };
        self.reveal = true;
        window.focus(&self.controls.handle(target, cx), cx);
        cx.stop_propagation();
        cx.notify();
    }
}
