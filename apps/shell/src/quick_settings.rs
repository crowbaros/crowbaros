// SPDX-License-Identifier: MIT
//! Quick Settings popover, transient volume/brightness OSD pill, and media key
//! handler.

#[cfg(test)]
mod tests;

mod input;
mod view;

use crowbar_ui::FocusPool;
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use input::Change;
use std::time::Instant;

use crate::{
    compositor::MediaKey,
    events::Event,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    quick_status::{OSD_DURATION, OsdKind, OsdState, QuickStatus},
    ui::{DOCK_HEIGHT, layer, with_margin},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Level {
    Volume,
    Brightness,
}

impl Level {
    fn minimum(self) -> u32 {
        match self {
            Self::Volume => 0,
            Self::Brightness => 5,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Volume => "Volume",
            Self::Brightness => "Brightness",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Control {
    Level(Level),
    Mute,
    Microphone,
    Wifi,
    Bluetooth,
    Settings,
    Lock,
    Power,
    Back,
    Suspend,
    Reboot,
    Off,
}

#[derive(Clone, Copy)]
struct Drag {
    level: Level,
    bounds: Bounds<Pixels>,
    value: u32,
}

pub(crate) struct QuickSettingsPopover {
    model: Entity<Model>,
    focus: FocusHandle,
    controls: FocusPool<Control>,
    power: bool,
    drag: Option<Drag>,
    busy: Option<Change>,
    queued: Option<Change>,
    error: Option<String>,
}

impl Popover for QuickSettingsPopover {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).popover::<Self>().is_some() {
            log::info!("SHELL quick-settings open=false");
        }
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl QuickSettingsPopover {
    fn order(&self, status: &QuickStatus) -> Vec<Control> {
        if self.power {
            return vec![Control::Back, Control::Suspend, Control::Reboot, Control::Off];
        }
        let mut order = Vec::new();
        if status.audio.available {
            order.extend([Control::Level(Level::Volume), Control::Mute]);
        }
        if status.brightness.available {
            order.push(Control::Level(Level::Brightness));
        }
        if status.audio.mic_available {
            order.push(Control::Microphone);
        }
        if status.wifi.available {
            order.push(Control::Wifi);
        }
        if status.bluetooth.available {
            order.push(Control::Bluetooth);
        }
        order.extend([Control::Settings, Control::Lock, Control::Power]);
        order
    }

    fn percent(&self, level: Level, status: &QuickStatus) -> u32 {
        if let Some(drag) = self.drag.filter(|drag| drag.level == level) {
            return drag.value;
        }
        if let Some(Change::Level(kind, value)) = self.queued.or(self.busy)
            && kind == level
        {
            return value;
        }
        match level {
            Level::Volume => status.audio.volume,
            Level::Brightness => status.brightness.percent,
        }
    }
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<QuickSettingsPopover>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    close_active_popover(&model, cx);
    log::info!("SHELL quick-settings open=true");
    let (tx, launcher) = {
        let m = model.read(cx);
        (m.tx.clone(), m.launcher_client.clone())
    };
    std::thread::spawn(move || {
        let status = launcher.quick_status();
        let _ = tx.send(Event::QuickStatus(status));
    });
    let model2 = model.clone();
    let result = cx.open_window(
        layer(
            "quick-settings",
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let focus = cx.focus_handle();
            w.focus(&focus, cx);
            cx.new(|_| QuickSettingsPopover {
                model: model2,
                focus,
                power: false,
                controls: FocusPool::new(),
                drag: None,
                busy: None,
                queued: None,
                error: None,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening quick settings: {e}"),
    }
}

pub(crate) struct OsdOverlay {
    model: Entity<Model>,
}

impl Render for OsdOverlay {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let Some(osd) = m.osd_state.clone() else {
            return div().size_full();
        };
        let fill_pct = if osd.muted { 0 } else { osd.percent.min(100) };
        let bar_w = 104.0f32;
        let fill_w = (bar_w * (fill_pct as f32 / 100.0)).round();

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .font_family("Manrope")
            .child(
                div()
                    .w(px(244.))
                    .h(px(40.))
                    .px(px(12.))
                    .rounded(px(10.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(
                        div()
                            .w(px(66.))
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.text))
                            .child(osd.kind.label(osd.muted)),
                    )
                    .child(
                        div()
                            .w(px(bar_w))
                            .h(px(7.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(rgb(p.surface))
                            .border_1()
                            .border_color(rgb(p.line))
                            .child(div().h_full().w(px(fill_w)).bg(rgb(p.accent))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .justify_end()
                            .font_family("IBM Plex Mono")
                            .text_size(px(11.))
                            .text_color(rgb(p.muted))
                            .child(osd.value_text()),
                    ),
            )
    }
}

pub(crate) fn close_osd(model: &Entity<Model>, cx: &mut App) {
    if let Some(w) = model.update(cx, |m, _| {
        m.osd_state = None;
        m.osd.take()
    }) {
        log::info!("SHELL osd show=false");
        let _ = w.update(cx, |_, w, _| w.remove_window());
    }
}

pub(crate) fn show_osd(model: &Entity<Model>, kind: OsdKind, percent: u32, muted: bool, cx: &mut App) {
    let seq = model.update(cx, |m, _| {
        m.osd_seq = m.osd_seq.wrapping_add(1);
        m.osd_state = Some(OsdState::new(kind, percent, muted, Instant::now(), m.osd_seq));
        m.osd_seq
    });
    log::info!(
        "SHELL osd show=true kind={} percent={} muted={}",
        kind.log_name(),
        percent,
        muted
    );
    if let Some(w) = model.read(cx).osd.and_then(|w| w.downcast::<OsdOverlay>()) {
        let _ = w.update(cx, |_, _, cx| cx.notify());
    } else {
        let model2 = model.clone();
        match cx.open_window(
            with_margin(
                layer(
                    "osd",
                    Layer::Overlay,
                    Anchor::BOTTOM,
                    248.,
                    44.,
                    Some(-1.),
                    KeyboardInteractivity::None,
                ),
                (px(0.), px(0.), px(DOCK_HEIGHT + 20.), px(0.)),
            ),
            move |_, cx| cx.new(|_| OsdOverlay { model: model2 }),
        ) {
            Ok(w) => model.update(cx, |m, _| m.osd = Some(w.into())),
            Err(e) => log::error!("Opening OSD overlay: {e}"),
        }
    }
    let dismiss_model = model.clone();
    cx.spawn(async move |cx| {
        cx.background_executor().timer(OSD_DURATION).await;
        cx.update(|cx| {
            let should_close = dismiss_model
                .read(cx)
                .osd_state
                .as_ref()
                .is_some_and(|osd| osd.sequence == seq && osd.is_expired(Instant::now()));
            if should_close || dismiss_model.read(cx).osd_seq == seq {
                close_osd(&dismiss_model, cx);
            }
        });
    })
    .detach();
}

pub(crate) fn handle_media_key(model: &Entity<Model>, key: MediaKey, cx: &mut App) {
    let (tx, launcher) = {
        let m = model.read(cx);
        (m.tx.clone(), m.launcher_client.clone())
    };
    std::thread::spawn(move || match key {
        MediaKey::VolumeUp => {
            if let Ok(audio) = launcher.step_volume(5) {
                let _ = tx.send(Event::Osd {
                    kind: OsdKind::Volume,
                    percent: audio.volume,
                    muted: audio.muted,
                });
                let _ = tx.send(Event::QuickStatus(launcher.quick_status()));
            }
        }
        MediaKey::VolumeDown => {
            if let Ok(audio) = launcher.step_volume(-5) {
                let _ = tx.send(Event::Osd {
                    kind: OsdKind::Volume,
                    percent: audio.volume,
                    muted: audio.muted,
                });
                let _ = tx.send(Event::QuickStatus(launcher.quick_status()));
            }
        }
        MediaKey::VolumeMute => {
            if let Ok(audio) = launcher.toggle_mute() {
                let _ = tx.send(Event::Osd {
                    kind: OsdKind::Volume,
                    percent: audio.volume,
                    muted: audio.muted,
                });
                let _ = tx.send(Event::QuickStatus(launcher.quick_status()));
            }
        }
        MediaKey::MicMute => {
            if let Ok(audio) = launcher.toggle_mic_mute() {
                let _ = tx.send(Event::Osd {
                    kind: OsdKind::Microphone,
                    percent: audio.volume,
                    muted: audio.mic_muted,
                });
                let _ = tx.send(Event::QuickStatus(launcher.quick_status()));
            }
        }
        MediaKey::BrightnessUp => {
            if let Ok(b) = launcher.step_brightness(10) {
                let _ = tx.send(Event::Osd {
                    kind: OsdKind::Brightness,
                    percent: b.percent,
                    muted: false,
                });
                let _ = tx.send(Event::QuickStatus(launcher.quick_status()));
            }
        }
        MediaKey::BrightnessDown => {
            if let Ok(b) = launcher.step_brightness(-10) {
                let _ = tx.send(Event::Osd {
                    kind: OsdKind::Brightness,
                    percent: b.percent,
                    muted: false,
                });
                let _ = tx.send(Event::QuickStatus(launcher.quick_status()));
            }
        }
    });
}
