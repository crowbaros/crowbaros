// SPDX-License-Identifier: MIT
//! Quick Settings popover, transient volume/brightness OSD pill, and media key
//! handler.

#[cfg(test)]
mod tests;

mod input;
mod scroll;
mod view;

use crowbar_theme::typography::TextSize;
use crowbar_ui::{FocusPool, Icon};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};
use std::time::Instant;

use crate::{
    compositor::MediaKey,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    quick_status::{
        Change, DISPLAY_SCALE_MAX_120, DISPLAY_SCALE_MIN_120, DeviceRequest, Level, OSD_DURATION, OsdKind, OsdState,
        OutputScale, QuickStatus,
    },
    theme::Palette,
    ui::{layer, with_margin},
};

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
    DisplayScaleDown,
    DisplayScaleUp,
    TextSizeDown,
    TextSizeUp,
    Microphone,
    Wifi,
    Bluetooth,
    Transfer,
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

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeviceRead {
    Checking,
    Ready,
    Failed,
}

pub(crate) struct QuickSettingsPopover {
    model: Entity<Model>,
    focus: FocusHandle,
    controls: FocusPool<Control>,
    power: bool,
    drag: Option<Drag>,
    devices: DeviceRead,
    error: Option<Change>,
    scroll: scroll::ControlList,
    reveal: bool,
    viewport: Size<Pixels>,
    target_output: Option<String>,
    scale_wheel_accum: f32,
    text_wheel_accum: f32,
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
        if self.devices != DeviceRead::Ready {
            return vec![Control::Settings, Control::Lock, Control::Power];
        }
        let mut order = Vec::new();
        if status.audio.available {
            order.extend([Control::Level(Level::Volume), Control::Mute]);
        }
        if status.brightness.available {
            order.push(Control::Level(Level::Brightness));
        }
        if status.display_scale.available() {
            order.extend([Control::DisplayScaleDown, Control::DisplayScaleUp]);
        }
        order.extend([Control::TextSizeDown, Control::TextSizeUp]);
        if status.audio.mic_available {
            order.push(Control::Microphone);
        }
        if status.wifi.available {
            order.push(Control::Wifi);
        }
        if status.bluetooth.available {
            order.push(Control::Bluetooth);
        }
        if status.transfer.available {
            order.push(Control::Transfer);
        }
        order.extend([Control::Settings, Control::Lock, Control::Power]);
        order
    }

    fn pending(&self, cx: &App) -> Option<Change> {
        self.model.read(cx).quick_requests.pending().cloned()
    }

    fn disabled(&self, id: Control, cx: &App) -> bool {
        let busy = self.pending(cx);
        match id {
            Control::Level(_) => busy.as_ref().is_some_and(|request| {
                !matches!(request, Change::Mute | Change::Microphone) && request.control() != id
            }),
            Control::DisplayScaleDown | Control::DisplayScaleUp => {
                if busy
                    .as_ref()
                    .is_some_and(|request| !matches!(request, Change::DisplayScale { .. }))
                {
                    return true;
                }
                let model = self.model.read(cx);
                let Some(scale) = self
                    .target_output
                    .as_deref()
                    .and_then(|name| model.quick_requests.display_scale_120(name, &model.quick_status))
                    .or_else(|| {
                        model
                            .quick_status
                            .display_scale
                            .outputs
                            .first()
                            .map(|output| output.scale_120)
                    })
                else {
                    return true;
                };
                match id {
                    Control::DisplayScaleDown => scale <= DISPLAY_SCALE_MIN_120,
                    Control::DisplayScaleUp => scale >= DISPLAY_SCALE_MAX_120,
                    _ => false,
                }
            }
            Control::TextSizeDown | Control::TextSizeUp => {
                if busy
                    .as_ref()
                    .is_some_and(|request| !matches!(request, Change::TextSize(_)))
                {
                    return true;
                }
                let size = self.text_size(cx);
                match id {
                    Control::TextSizeDown => size.smaller().is_none(),
                    _ => size.larger().is_none(),
                }
            }
            Control::Mute | Control::Microphone | Control::Wifi | Control::Bluetooth | Control::Transfer => {
                busy.is_some()
            }
            _ => false,
        }
    }

    fn text_size(&self, cx: &App) -> TextSize {
        text_size(self.model.read(cx))
    }

    fn percent(&self, level: Level, status: &QuickStatus, cx: &App) -> u32 {
        if let Some(drag) = self.drag.filter(|drag| drag.level == level) {
            return drag.value;
        }
        self.model.read(cx).quick_requests.level(level, status)
    }

    fn resolve_target_output<'a>(&self, status: &'a QuickStatus, window: &Window, cx: &App) -> Option<&'a OutputScale> {
        target_output(status, self.target_output.as_deref(), window, cx)
    }

    fn display_scale_120(&self, output: &str, status: &QuickStatus, cx: &App) -> u32 {
        self.model
            .read(cx)
            .quick_requests
            .display_scale_120(output, status)
            .unwrap_or(DISPLAY_SCALE_MIN_120)
    }
}

pub(crate) fn target_output<'a>(
    status: &'a QuickStatus,
    preferred: Option<&str>,
    window: &Window,
    cx: &App,
) -> Option<&'a OutputScale> {
    let display = window.display(cx);
    let origin = display.as_ref().map(|d| {
        let b = d.bounds();
        (
            f32::from(b.origin.x).round() as i32,
            f32::from(b.origin.y).round() as i32,
        )
    });
    let physical = display
        .as_ref()
        .and_then(|d| d.physical_size())
        .map(|s| (s.width.0, s.height.0));
    status.display_scale.resolve_target(preferred, origin, physical)
}

pub(crate) fn toggle(model: Entity<Model>, cx: &mut App) {
    if model.read(cx).popover::<QuickSettingsPopover>().is_some() {
        close_active_popover(&model, cx);
        return;
    }
    close_active_popover(&model, cx);
    log::info!("SHELL quick-settings open=true");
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
            cx.new(|cx| {
                input::watch_transfer(cx);
                QuickSettingsPopover {
                    model: model2,
                    focus,
                    power: false,
                    controls: FocusPool::new(),
                    drag: None,
                    devices: DeviceRead::Checking,
                    error: None,
                    scroll: scroll::ControlList::default(),
                    reveal: false,
                    viewport: Size::default(),
                    target_output: None,
                    scale_wheel_accum: 0.0,
                    text_wheel_accum: 0.0,
                }
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
            });
            input::dispatch(&model, DeviceRequest::Read, cx);
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening quick settings: {e}"),
    }
}

impl OsdKind {
    fn icon(self, muted: bool) -> Icon {
        match self {
            Self::Microphone if muted => Icon::MicrophoneOff,
            Self::Microphone => Icon::Microphone,
            Self::Brightness => Icon::Brightness,
            Self::DisplayScale => Icon::Display,
            Self::Volume if muted => Icon::Muted,
            Self::Volume => Icon::Volume,
        }
    }
}

pub(crate) struct OsdOverlay {
    model: Entity<Model>,
    input_region_scheduled: bool,
    input_region_set: bool,
}

impl Render for OsdOverlay {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.input_region_scheduled {
            self.input_region_scheduled = true;
            cx.on_next_frame(window, |osd, window, _| {
                osd.input_region_set = true;
                window.set_input_region(Some(&[]));
            });
        }
        let viewport = window.viewport_size();
        let m = self.model.read(cx);
        let p = osd_palette(m, viewport.width);
        let Some(osd) = m.osd_state.clone() else {
            return div().size_full();
        };
        let wanted = osd_height(p);
        if viewport.width > px(0.) && (viewport.height - wanted).abs() >= px(1.) {
            cx.defer_in(window, move |_, window, _| {
                let width = window.viewport_size().width;
                window.resize(size(width, wanted));
            });
        }
        let compact = viewport.width < p.grow(280.);
        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .font(p.interface.font())
            .child(
                div()
                    .debug_selector(|| "osd-pill".into())
                    .h(p.grow(OSD_PILL))
                    .max_w(viewport.width.min(p.grow(380.)))
                    .min_w_0()
                    .px(px(if compact { 8. } else { 12. }))
                    .rounded(px(12.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.22)))
                    .flex()
                    .items_center()
                    .gap(px(if compact { 6. } else { 8. }))
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.text))
                    .child(
                        div()
                            .flex_shrink_0()
                            .child(p.icon(osd.kind.icon(osd.muted), p.text, 16.)),
                    )
                    .child(
                        div()
                            .min_w_0()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .font_weight(p.interface.emphasis())
                            .child(osd.kind.label()),
                    )
                    .when_some(osd.detail.clone(), |d, detail| {
                        d.child(
                            div()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_color(rgb(p.muted))
                                .child(detail),
                        )
                    })
                    .when(!compact, |d| {
                        d.when_some(osd.bar_fraction(), |d, fraction| {
                            d.child(
                                div()
                                    .w(px(80.))
                                    .flex_shrink_0()
                                    .h(px(5.))
                                    .rounded_full()
                                    .overflow_hidden()
                                    .bg(rgba((p.text << 8) | 0x35))
                                    .child(
                                        div()
                                            .h_full()
                                            .w(relative(fraction))
                                            .rounded_full()
                                            .bg(rgb(crowbar_ui::compact::signal(p.ui))),
                                    ),
                            )
                        })
                    })
                    .child(
                        div()
                            .debug_selector(|| "osd-value".into())
                            .flex_shrink_0()
                            .text_color(rgb(p.muted))
                            .whitespace_nowrap()
                            .when(osd.level().is_some(), |d| d.w(p.grow(40.)).text_right())
                            .child(osd.value_text()),
                    ),
            )
    }
}

const OSD_PILL: f32 = 38.;
const OSD_EDGE: f32 = 8.;

fn osd_palette(model: &Model, layer_width: Pixels) -> Palette {
    crate::ui::display_palette(model.palette(), f32::from(layer_width) + 2. * OSD_EDGE)
}

fn osd_height(p: Palette) -> Pixels {
    p.grow(OSD_PILL) + px(6.)
}

pub(crate) fn refresh_display_scales(model: &Entity<Model>, cx: &mut App) {
    input::dispatch(model, DeviceRequest::ReadOutputs, cx);
}

/// Reads every device and display again, as opening Quick Settings does.
pub(crate) fn read_devices(model: &Entity<Model>, cx: &mut App) -> async_channel::Receiver<Result<(), String>> {
    input::dispatch_waiting(model, DeviceRequest::Read, cx)
}

/// The person's text size once every change the shell has queued lands.
pub(crate) fn text_size(model: &Model) -> TextSize {
    let saved = model
        .quick_status
        .text_size
        .map_or(model.palette().text_size(), |noted| noted.size);
    model.quick_requests.text_size(saved)
}

/// Makes `change` as a Quick Settings control does, in order with the panel
/// and media keys, and returns where its outcome arrives.
pub(crate) fn change(
    model: &Entity<Model>,
    change: Change,
    cx: &mut App,
) -> async_channel::Receiver<Result<(), String>> {
    input::dispatch_waiting(model, DeviceRequest::Set(change), cx)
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
    show_osd_with_detail(model, kind, percent, muted, None, cx);
}

pub(crate) fn show_osd_with_detail(
    model: &Entity<Model>,
    kind: OsdKind,
    percent: u32,
    muted: bool,
    detail: Option<String>,
    cx: &mut App,
) {
    let seq = model.update(cx, |m, _| {
        m.osd_seq = m.osd_seq.wrapping_add(1);
        m.osd_state = Some(OsdState::new(kind, percent, muted, Instant::now(), m.osd_seq).with_detail(detail));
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
                    Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
                    0.,
                    osd_height(model.read(cx).palette()).into(),
                    Some(-1.),
                    KeyboardInteractivity::None,
                ),
                (
                    px(0.),
                    px(OSD_EDGE),
                    px(f32::from(model.read(cx).surface_style().dock_height()) + 20.),
                    px(OSD_EDGE),
                ),
            ),
            move |_, cx| {
                cx.new(|_| OsdOverlay {
                    model: model2,
                    input_region_scheduled: false,
                    input_region_set: false,
                })
            },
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
    let request = match key {
        MediaKey::VolumeUp => DeviceRequest::Step(Level::Volume, 5),
        MediaKey::VolumeDown => DeviceRequest::Step(Level::Volume, -5),
        MediaKey::VolumeMute => DeviceRequest::Set(Change::Mute),
        MediaKey::MicMute => DeviceRequest::Set(Change::Microphone),
        MediaKey::BrightnessUp => DeviceRequest::Step(Level::Brightness, 10),
        MediaKey::BrightnessDown => DeviceRequest::Step(Level::Brightness, -10),
    };
    input::dispatch(model, request, cx);
}
