// SPDX-License-Identifier: MIT
use super::{Control, Level, QuickSettingsPopover};
use crate::{
    events::Event,
    launcher_client::LauncherClient,
    model::{Popover, activate_app},
    quick_status::{AudioQuickState, BluetoothQuickState, BrightnessState, OsdKind, QuickStatus, WifiQuickState},
};
use crowbar_actions::power::PowerAct;
use crowbar_protocol::launcher::power_word;
use gpui::*;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Change {
    Level(Level, u32),
    Mute,
    Microphone,
    Wifi(bool),
    Bluetooth(bool),
}

enum Update {
    Audio(AudioQuickState, OsdKind),
    Brightness(BrightnessState),
    Wifi(WifiQuickState),
    Bluetooth(BluetoothQuickState),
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
        }
    }

    pub(super) fn control(self) -> Control {
        match self {
            Self::Level(level, _) => Control::Level(level),
            Self::Mute => Control::Mute,
            Self::Microphone => Control::Microphone,
            Self::Wifi(_) => Control::Wifi,
            Self::Bluetooth(_) => Control::Bluetooth,
        }
    }
}

impl Update {
    fn publish(self, status: &mut QuickStatus) -> Option<Event> {
        match self {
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
        }
    }
}

impl QuickSettingsPopover {
    pub(super) fn change(&mut self, request: Change, cx: &mut Context<Self>) {
        if let Some(active) = self.busy {
            if matches!(request, Change::Level(..)) && request.control() == active.control() {
                self.queued = (request != active).then_some(request);
                cx.notify();
            }
            return;
        }
        self.busy = Some(request);
        self.error = None;
        cx.notify();
        let launcher = self.model.read(cx).launcher_client.clone();
        let task = cx.background_executor().spawn(async move { request.apply(&launcher) });
        let panel = cx.entity();
        cx.spawn(async move |_, cx| {
            let result = task.await;
            panel.update(cx, |this, cx| {
                this.busy = None;
                let next = this.queued.take();
                match result {
                    Ok(update) => {
                        this.model.update(cx, |model, _| {
                            if let Some(event) = update.publish(&mut model.quick_status)
                                && next.is_none()
                            {
                                let _ = model.tx.send(event);
                            }
                        });
                        if let Some(next) = next {
                            this.change(next, cx);
                        }
                    }
                    Err(_) => {
                        this.error = Some(request);
                        this.reveal = Some(request.control());
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn switch_page(&mut self, power: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.drag = None;
        self.power = power;
        let first = if power { Control::Back } else { Control::Power };
        self.reveal = Some(first);
        window.focus(&self.controls.handle(first, cx), cx);
        cx.notify();
    }

    pub(super) fn activate(&mut self, control: Control, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let status = &model.read(cx).quick_status;
        if !self.order(status).contains(&control) || self.drag.is_some() {
            return;
        }
        match control {
            Control::Mute => self.change(Change::Mute, cx),
            Control::Microphone => self.change(Change::Microphone, cx),
            Control::Wifi => self.change(Change::Wifi(!status.wifi.powered), cx),
            Control::Bluetooth => self.change(Change::Bluetooth(!status.bluetooth.powered), cx),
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
        {
            return;
        }
        let status = &self.model.read(cx).quick_status;
        let order = self.order(status);
        let focused = order
            .iter()
            .position(|id| self.controls.get(id).is_some_and(|h| h.is_focused(window)));
        if let Some(Control::Level(level)) = focused.map(|index| order[index]) {
            let current = self.percent(level, status);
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
            .find(|item| !self.disabled(*item))
        else {
            return;
        };
        self.reveal = Some(target);
        window.focus(&self.controls.handle(target, cx), cx);
        cx.stop_propagation();
        cx.notify();
    }
}
