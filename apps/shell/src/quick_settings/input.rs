// SPDX-License-Identifier: MIT
use super::{Change, Control, DeviceRead, DeviceRequest, Level, QuickSettingsPopover};
use crate::{
    compositor::CompositorClient,
    events::Event,
    launcher_client::LauncherClient,
    model::{Model, Popover},
    quick_status::{
        AudioQuickState, BluetoothQuickState, BrightnessState, DISPLAY_SCALE_MAX_120, DISPLAY_SCALE_MIN_120,
        DisplayScaleQuickState, OsdKind, QuickStatus, TransferQuickState, WifiQuickState, step_display_scale_120,
    },
};
use crowbar_actions::power::PowerAct;
use crowbar_protocol::launcher::power_word;
use crowbar_theme::typography::TextSize;
use gpui::*;

enum Update {
    All(QuickStatus),
    Audio(AudioQuickState, OsdKind),
    Brightness(BrightnessState),
    Wifi(WifiQuickState),
    Bluetooth(BluetoothQuickState),
    Transfer(TransferQuickState),
    DisplayScales(DisplayScaleQuickState),
    DisplayScale { output: String, scale_120: u32 },
    TextSize { size: TextSize, revision: u64 },
}

impl DeviceRequest {
    fn apply(self, launcher: &LauncherClient, compositor: &CompositorClient) -> Result<Update, String> {
        match self {
            Self::Read => {
                let status = launcher.quick_status()?;
                let transfer = launcher.transfer_status().unwrap_or_default();
                let display_scale = compositor
                    .outputs()
                    .map_or_default(DisplayScaleQuickState::from_outputs);
                Ok(Update::All(
                    status.with_transfer(transfer).with_display_scale(display_scale),
                ))
            }
            Self::ReadTransfer => Ok(Update::Transfer(launcher.transfer_status().unwrap_or_default())),
            Self::ReadOutputs => Ok(Update::DisplayScales(
                compositor
                    .outputs()
                    .map_or_default(DisplayScaleQuickState::from_outputs),
            )),
            Self::Set(change) => change.apply(launcher, compositor),
            Self::Step(Level::Volume, delta) => launcher
                .step_volume(delta)
                .map(|audio| Update::Audio(audio, OsdKind::Volume)),
            Self::Step(Level::Brightness, delta) => launcher.step_brightness(delta).map(Update::Brightness),
        }
    }

    fn superseded_by(&self, next: Option<&Self>) -> bool {
        match (self, next) {
            (Self::Set(Change::Level(a, _)), Some(Self::Set(Change::Level(b, _)))) => a == b,
            (
                Self::Set(Change::DisplayScale { output: a, .. }),
                Some(Self::Set(Change::DisplayScale { output: b, .. })),
            ) => a == b,
            (Self::Set(Change::TextSize(_)), Some(Self::Set(Change::TextSize(_)))) => true,
            _ => false,
        }
    }
}

impl Change {
    fn apply(self, launcher: &LauncherClient, compositor: &CompositorClient) -> Result<Update, String> {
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
            Self::DisplayScale { output, scale_120 } => compositor
                .set_output_scale(&output, scale_120)
                .map(|()| Update::DisplayScale { output, scale_120 })
                .map_err(|e| e.to_string()),
            Self::TextSize(size) => launcher
                .set_text_size(size)
                .map(|revision| Update::TextSize { size, revision }),
        }
    }

    pub(super) fn control(&self) -> Control {
        match self {
            Self::Level(level, _) => Control::Level(*level),
            Self::Mute => Control::Mute,
            Self::Microphone => Control::Microphone,
            Self::Wifi(_) => Control::Wifi,
            Self::Bluetooth(_) => Control::Bluetooth,
            Self::Transfer(_) => Control::Transfer,
            Self::DisplayScale { .. } => Control::DisplayScaleDown,
            Self::TextSize(_) => Control::TextSizeDown,
        }
    }
}

impl Update {
    fn publish(self, status: &mut QuickStatus, appearance_shown: u64) -> Option<Event> {
        match self {
            Self::All(current) => {
                *status = QuickStatus {
                    text_size: status.text_size,
                    ..current
                };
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
            Self::DisplayScales(scales) => {
                status.display_scale = scales;
                None
            }
            Self::DisplayScale { output, scale_120 } => {
                status.display_scale.update_scale(&output, scale_120);
                None
            }
            Self::TextSize { size, revision } => {
                status.text_size_saved(size, revision, appearance_shown);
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

pub(super) fn dispatch(model: &Entity<Model>, request: DeviceRequest, cx: &mut App) {
    if model.update(cx, |m, _| m.quick_requests.enqueue(request.clone())) {
        run(model, request, cx);
    }
}

/// Queues `request` behind any Quick Settings or media key work and returns
/// where its outcome arrives once Base or Fulcrum answers.
pub(crate) fn dispatch_waiting(
    model: &Entity<Model>,
    request: DeviceRequest,
    cx: &mut App,
) -> async_channel::Receiver<Result<(), String>> {
    let (done, outcome) = async_channel::bounded(1);
    if model.update(cx, |m, _| m.quick_requests.enqueue_waiting(request.clone(), done)) {
        run(model, request, cx);
    }
    outcome
}

fn run(model: &Entity<Model>, mut request: DeviceRequest, cx: &mut App) {
    let model = model.clone();
    let (launcher, compositor) = {
        let m = model.read(cx);
        (m.launcher_client.clone(), m.compositor.clone())
    };
    cx.spawn(async move |cx| {
        loop {
            let client = launcher.clone();
            let comp = compositor.clone();
            let req = request.clone();
            let result = cx
                .background_executor()
                .spawn(async move { req.apply(&client, &comp) })
                .await;
            let next = cx.update(|cx| {
                let failed = result.is_err();
                if request == DeviceRequest::ReadTransfer
                    && matches!(&result, Ok(Update::Transfer(value)) if *value == model.read(cx).quick_status.transfer)
                {
                    return model.update(cx, |m, _| m.quick_requests.advance());
                }
                if request == DeviceRequest::ReadOutputs
                    && matches!(&result, Ok(Update::DisplayScales(value)) if *value == model.read(cx).quick_status.display_scale)
                {
                    return model.update(cx, |m, _| m.quick_requests.advance());
                }
                let outcome = result.as_ref().map(drop).map_err(Clone::clone);
                let next = model.update(cx, |m, _| {
                    let next = m.quick_requests.finish(outcome);
                    let shown = m.appearance_revision;
                    if let Ok(update) = result
                        && let Some(event) = update.publish(&mut m.quick_status, shown)
                        && !request.superseded_by(next.as_ref())
                    {
                        let _ = m.tx.send(event);
                    }
                    next
                });
                if request != DeviceRequest::Read {
                    let _ = model.read(cx).tx.send(Event::DevicesChanged);
                }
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
                            && let DeviceRequest::Set(change) = &request
                            && !request.superseded_by(next.as_ref())
                        {
                            panel.error = Some(change.clone());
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

pub(super) fn accumulate_wheel_step(accum: &mut f32, delta: ScrollDelta) -> i32 {
    match delta {
        ScrollDelta::Lines(point) => {
            if point.y == 0.0 {
                return 0;
            }
            if point.y.abs() >= 1.0 {
                *accum = 0.0;
                return if point.y > 0.0 { 1 } else { -1 };
            }
            *accum += point.y;
            let steps = accum.trunc() as i32;
            *accum -= steps as f32;
            steps
        }
        ScrollDelta::Pixels(point) => {
            let y = f32::from(point.y);
            if y == 0.0 {
                return 0;
            }
            *accum += y / 45.0;
            let steps = accum.trunc() as i32;
            *accum -= steps as f32;
            steps
        }
    }
}

impl QuickSettingsPopover {
    pub(super) fn change(&mut self, request: Change, cx: &mut Context<Self>) {
        if self.devices != DeviceRead::Ready {
            return;
        }
        let blocked = match &request {
            Change::DisplayScale { .. } => self
                .pending(cx)
                .is_some_and(|pending| !matches!(pending, Change::DisplayScale { .. })),
            Change::TextSize(_) => self
                .pending(cx)
                .is_some_and(|pending| !matches!(pending, Change::TextSize(_))),
            _ => self.disabled(request.control(), cx),
        };
        if blocked {
            return;
        }
        self.error = None;
        dispatch(&self.model, DeviceRequest::Set(request), cx);
        cx.notify();
    }

    pub(super) fn set_display_scale(&mut self, next: u32, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.model.read(cx).quick_status.clone();
        let Some(target) = self.resolve_target_output(&status, window, cx).cloned() else {
            return;
        };
        self.target_output = Some(target.name.clone());
        let current = self.display_scale_120(&target.name, &status, cx);
        if next == current {
            return;
        }
        self.change(
            Change::DisplayScale {
                output: target.name,
                scale_120: next,
            },
            cx,
        );
        if next <= DISPLAY_SCALE_MIN_120
            && self
                .controls
                .get(&Control::DisplayScaleDown)
                .is_some_and(|h| h.is_focused(window))
        {
            window.focus(&self.controls.handle(Control::DisplayScaleUp, cx), cx);
        } else if next >= DISPLAY_SCALE_MAX_120
            && self
                .controls
                .get(&Control::DisplayScaleUp)
                .is_some_and(|h| h.is_focused(window))
        {
            window.focus(&self.controls.handle(Control::DisplayScaleDown, cx), cx);
        }
    }

    pub(super) fn step_display_scale(&mut self, steps: i32, window: &mut Window, cx: &mut Context<Self>) {
        let status = self.model.read(cx).quick_status.clone();
        let Some(target) = self.resolve_target_output(&status, window, cx).cloned() else {
            return;
        };
        let current = self.display_scale_120(&target.name, &status, cx);
        let next = step_display_scale_120(current, steps);
        self.set_display_scale(next, window, cx);
    }

    pub(super) fn set_text_size(&mut self, next: TextSize, window: &mut Window, cx: &mut Context<Self>) {
        if next == self.text_size(cx) {
            return;
        }
        self.change(Change::TextSize(next), cx);
        let (ended, other) = if next.smaller().is_none() {
            (Control::TextSizeDown, Control::TextSizeUp)
        } else if next.larger().is_none() {
            (Control::TextSizeUp, Control::TextSizeDown)
        } else {
            return;
        };
        if self.controls.get(&ended).is_some_and(|h| h.is_focused(window)) {
            window.focus(&self.controls.handle(other, cx), cx);
        }
    }

    pub(super) fn step_text_size(&mut self, steps: i32, window: &mut Window, cx: &mut Context<Self>) {
        let step = if steps < 0 { TextSize::smaller } else { TextSize::larger };
        let next = (0..steps.unsigned_abs()).fold(self.text_size(cx), |size, _| step(size).unwrap_or(size));
        self.set_text_size(next, window, cx);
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
            Control::DisplayScaleDown => self.step_display_scale(-1, window, cx),
            Control::DisplayScaleUp => self.step_display_scale(1, window, cx),
            Control::TextSizeDown => self.step_text_size(-1, window, cx),
            Control::TextSizeUp => self.step_text_size(1, window, cx),
            Control::Microphone => self.change(Change::Microphone, cx),
            Control::Wifi => self.change(Change::Wifi(!status.wifi.powered), cx),
            Control::Bluetooth => self.change(Change::Bluetooth(!status.bluetooth.powered), cx),
            Control::Transfer => self.change(Change::Transfer(!status.transfer.discoverable), cx),
            Control::Settings => {
                let (launcher, compositor, tx) = {
                    let m = model.read(cx);
                    (m.launcher_client.clone(), m.compositor.clone(), m.tx.carrying())
                };
                self.close(window, cx);
                launcher.launch_studio_settings(None, compositor, tx);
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
        if let Some(Control::DisplayScaleDown | Control::DisplayScaleUp) = focused.map(|index| order[index]) {
            match key.key.as_str() {
                "left" => {
                    cx.stop_propagation();
                    self.step_display_scale(-1, window, cx);
                    return;
                }
                "right" => {
                    cx.stop_propagation();
                    self.step_display_scale(1, window, cx);
                    return;
                }
                "home" => {
                    cx.stop_propagation();
                    self.set_display_scale(DISPLAY_SCALE_MIN_120, window, cx);
                    return;
                }
                "end" => {
                    cx.stop_propagation();
                    self.set_display_scale(DISPLAY_SCALE_MAX_120, window, cx);
                    return;
                }
                _ => {}
            }
        }
        if let Some(Control::TextSizeDown | Control::TextSizeUp) = focused.map(|index| order[index]) {
            let target = match key.key.as_str() {
                "left" => Some(self.text_size(cx).smaller()),
                "right" => Some(self.text_size(cx).larger()),
                "home" => Some(TextSize::STOPS.first().copied()),
                "end" => Some(TextSize::STOPS.last().copied()),
                _ => None,
            };
            if let Some(size) = target {
                cx.stop_propagation();
                if let Some(size) = size {
                    self.set_text_size(size, window, cx);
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

#[cfg(test)]
mod tests {
    use super::{QuickStatus, TextSize, Update};
    use crate::quick_status::SavedTextSize;

    #[test]
    fn a_device_read_and_an_older_reply_leave_the_newest_saved_text_size() {
        let size = |px| TextSize::new(px).unwrap();
        let newest = Some(SavedTextSize {
            size: size(16),
            revision: 11,
        });
        let mut status = QuickStatus::default();
        let _ = Update::TextSize {
            size: size(20),
            revision: 9,
        }
        .publish(&mut status, 9);
        assert_eq!(status.text_size, None);
        let _ = Update::TextSize {
            size: size(16),
            revision: 11,
        }
        .publish(&mut status, 9);
        assert_eq!(status.text_size, newest);
        let mut read = QuickStatus::default();
        read.audio.volume = 40;
        let _ = Update::All(read).publish(&mut status, 9);
        assert_eq!((status.audio.volume, status.text_size), (40, newest));
        let _ = Update::TextSize {
            size: size(12),
            revision: 10,
        }
        .publish(&mut status, 9);
        assert_eq!(status.text_size, newest);
    }
}
