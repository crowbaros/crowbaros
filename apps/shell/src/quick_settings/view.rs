// SPDX-License-Identifier: MIT
mod layout;

use super::{Change, Control, DeviceRead, Drag, Level, OsdKind, QuickSettingsPopover, input};
use crate::{
    model::Popover,
    quick_status::{QuickStatus, scale_120_to_percent},
    theme::Palette,
    ui::{Close, hint},
};
use crowbar_ui::Icon;
use crowbar_ui::{
    bind_activate,
    compact::{focus_ring, signal},
    toggle_pill,
};
use gpui::{prelude::*, *};
use layout::Layout;
use std::{cell::Cell, rc::Rc};

impl Control {
    fn row(self) -> Control {
        match self {
            Self::Mute => Self::Level(Level::Volume),
            Self::DisplayScaleUp => Self::DisplayScaleDown,
            Self::TextSizeUp => Self::TextSizeDown,
            Self::Lock => Self::Power,
            _ => self,
        }
    }

    fn name(self, status: &QuickStatus) -> &'static str {
        match self {
            Self::Level(level) => level.name(),
            Self::Mute if status.audio.muted => "Unmute output",
            Self::Mute => "Mute output",
            Self::DisplayScaleDown => "Decrease display scale",
            Self::DisplayScaleUp => "Increase display scale",
            Self::TextSizeDown => "Decrease text size",
            Self::TextSizeUp => "Increase text size",
            Self::Microphone => "Microphone",
            Self::Wifi => "Wi-Fi",
            Self::Bluetooth => "Bluetooth",
            Self::Transfer => "Transfer",
            Self::Settings => "Studio Settings",
            Self::Lock => "Lock",
            Self::Power => "Power",
            Self::Back => "Back",
            Self::Suspend => "Suspend",
            Self::Reboot => "Reboot",
            Self::Off => "Power Off",
        }
    }

    pub(super) fn icon(self, status: &QuickStatus) -> Icon {
        match self {
            Self::Level(Level::Volume) | Self::Mute => OsdKind::Volume.icon(status.audio.muted),
            Self::Level(Level::Brightness) => Icon::Brightness,
            Self::DisplayScaleDown | Self::DisplayScaleUp => Icon::Display,
            Self::TextSizeDown | Self::TextSizeUp => Icon::Text,
            Self::Microphone => OsdKind::Microphone.icon(status.audio.mic_muted),
            Self::Wifi if !status.wifi.powered => Icon::WifiOff,
            Self::Wifi => Icon::Wifi,
            Self::Bluetooth if !status.bluetooth.powered => Icon::BluetoothOff,
            Self::Bluetooth => Icon::Bluetooth,
            Self::Transfer => Icon::Transfer,
            Self::Settings => Icon::Settings,
            Self::Lock => Icon::Lock,
            Self::Power | Self::Off => Icon::Power,
            Self::Back => Icon::ChevronLeft,
            Self::Suspend => Icon::Suspend,
            Self::Reboot => Icon::Reboot,
        }
    }
}

impl Change {
    fn progress(&self) -> &'static str {
        match self {
            Self::Level(Level::Volume, _) => "Setting volume…",
            Self::Level(Level::Brightness, _) => "Setting brightness…",
            Self::Mute => "Updating output…",
            Self::Microphone => "Updating microphone…",
            Self::Wifi(true) | Self::Bluetooth(true) => "Turning on…",
            Self::Wifi(false) | Self::Bluetooth(false) => "Turning off…",
            Self::Transfer(true) => "Making discoverable…",
            Self::Transfer(false) => "Hiding from nearby devices…",
            Self::DisplayScale { .. } => "Updating scale…",
            Self::TextSize(_) => "Updating text size…",
        }
    }

    fn short_failure(&self) -> &'static str {
        match self {
            Self::Level(Level::Volume, _) => "Volume unchanged",
            Self::Level(Level::Brightness, _) => "Brightness unchanged",
            Self::Mute => "Mute unchanged",
            Self::DisplayScale { .. } => "Scale unchanged",
            Self::TextSize(_) => "Text size unchanged",
            _ => "No change. Try again.",
        }
    }

    fn failure(&self) -> &'static str {
        match self {
            Self::Level(Level::Volume, _) => "Couldn’t set the volume. Try again.",
            Self::Level(Level::Brightness, _) => "Couldn’t set the brightness. Try again.",
            Self::Mute => "Couldn’t change output mute. Try again.",
            Self::Microphone => "Couldn’t change the microphone. Try again.",
            Self::Wifi(true) => "Couldn’t turn on Wi-Fi. Try again.",
            Self::Wifi(false) => "Couldn’t turn off Wi-Fi. Try again.",
            Self::Bluetooth(true) => "Couldn’t turn on Bluetooth. Try again.",
            Self::Bluetooth(false) => "Couldn’t turn off Bluetooth. Try again.",
            Self::Transfer(true) => "Couldn’t make this device discoverable. Try again.",
            Self::Transfer(false) => "Couldn’t hide this device. Try again.",
            Self::DisplayScale { .. } => "Couldn’t set the display scale. Try again.",
            Self::TextSize(_) => "Couldn’t set the text size. Try again.",
        }
    }
}

struct StepRow {
    id: &'static str,
    label: &'static str,
    detail: Option<String>,
    readout: String,
    fraction: f32,
    icon: Icon,
    down: Control,
    up: Control,
}

impl Drag {
    fn value_at(&self, x: Pixels) -> u32 {
        let start = self.level.minimum() as f32;
        let fraction = ((x - self.bounds.left()) / self.bounds.size.width.max(px(1.))).clamp(0., 1.);
        (start + fraction * (100. - start)).round() as u32
    }
}

impl QuickSettingsPopover {
    fn move_drag(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.scroll.scrolled) {
            cx.notify();
        }
        if self.scroll.dragging() {
            self.scroll.drag(event);
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(drag) = &mut self.drag else { return };
        if !event.dragging() {
            self.drag = None;
            cx.notify();
            return;
        }
        let value = drag.value_at(event.position.x);
        if value != drag.value {
            drag.value = value;
            cx.notify();
        }
    }

    fn release_drag(&mut self, event: &MouseUpEvent, _: &mut Window, cx: &mut Context<Self>) {
        if event.button != MouseButton::Left {
            return;
        }
        if self.scroll.release() {
            cx.stop_propagation();
            cx.notify();
            return;
        }
        let Some(drag) = self.drag.take() else { return };
        let value = drag.value_at(event.position.x);
        let status = &self.model.read(cx).quick_status;
        if self.order(status).contains(&Control::Level(drag.level)) && value != self.percent(drag.level, status, cx) {
            self.change(Change::Level(drag.level, value), cx);
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn escape(&mut self, _: &Close, window: &mut Window, cx: &mut Context<Self>) {
        if self.drag.take().is_some() || self.scroll.release() {
            cx.notify();
        } else if self.power {
            self.switch_page(false, window, cx);
        } else {
            self.close(window, cx);
        }
    }

    fn slider(&mut self, level: Level, window: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = Control::Level(level);
        let focus = self.controls.handle(id, cx);
        let model = self.model.read(cx);
        let p = model.palette();
        let status = &model.quick_status;
        let disabled = self.disabled(id, cx);
        let percent = self.percent(level, status, cx);
        let min = level.minimum();
        let value = (percent.saturating_sub(min) as f32 / (100 - min) as f32).clamp(0., 1.);
        let muted = level == Level::Volume && status.audio.muted;
        let color = if muted || disabled { p.muted } else { signal(p.ui) };
        let area = Rc::new(Cell::new(None));
        let position = area.clone();
        let track = canvas(
            move |bounds, _, _| {
                let inset = px(7.);
                let width = (bounds.size.width - inset * 2.).max(px(1.));
                let rail = Bounds::new(
                    point(bounds.left() + inset, bounds.center().y - px(2.5)),
                    size(width, px(5.)),
                );
                area.set(Some(rail));
                rail
            },
            move |_, rail, window, _| {
                let fill_width = rail.size.width * value;
                window.paint_quad(fill(rail, rgba((p.text << 8) | 0x35)).corner_radii(px(2.5)));
                if fill_width > px(0.) {
                    let filled = Bounds::new(rail.origin, size(fill_width, rail.size.height));
                    window.paint_quad(fill(filled, rgb(color)).corner_radii(px(2.5)));
                }
                let center = point(rail.left() + fill_width, rail.center().y);
                let handle = Bounds::new(center - point(px(7.), px(7.)), size(px(14.), px(14.)));
                window.paint_quad(fill(handle, rgb(color)).corner_radii(px(7.)));
            },
        )
        .size_full();
        div()
            .id(level.name())
            .track_focus(&focus)
            .role(Role::Slider)
            .aria_label(level.name())
            .when(level == Level::Volume, |d| {
                d.aria_description(status.audio.sink_name.clone())
            })
            .aria_disabled(disabled)
            .aria_numeric_value(f64::from(percent))
            .aria_min_numeric_value(f64::from(min))
            .aria_max_numeric_value(100.)
            .aria_numeric_value_step(5.)
            .aria_value(if muted {
                format!("{percent}%, muted")
            } else {
                format!("{percent}%")
            })
            .min_w_0()
            .flex_1()
            .h(px(Layout::fit(window.viewport_size(), p.text_size()).slider))
            .rounded(px(6.))
            .when(focus.is_focused(window) && window.last_input_was_keyboard(), |d| {
                focus_ring(d, p.ui)
            })
            .when(!disabled, |d| {
                d.cursor_pointer().on_mouse_down(
                    MouseButton::Left,
                    cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                        let Some(bounds) = position.get() else { return };
                        let mut drag = Drag {
                            level,
                            bounds,
                            value: percent,
                        };
                        drag.value = drag.value_at(event.position.x);
                        this.scroll.release();
                        this.drag = Some(drag);
                        window.focus(&focus, cx);
                        cx.stop_propagation();
                        cx.notify();
                    }),
                )
            })
            .child(track)
    }

    fn action(&mut self, id: Control, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let handle = self.controls.handle(id, cx);
        let model = self.model.read(cx);
        let status = &model.quick_status;
        let p = model.palette();
        let toggle = match id {
            Control::Microphone => Some(!status.audio.mic_muted),
            Control::Wifi => Some(status.wifi.powered),
            Control::Bluetooth => Some(status.bluetooth.powered),
            Control::Transfer => Some(status.transfer.discoverable),
            _ => None,
        };
        let disabled = self.disabled(id, cx);
        let name = id.name(status);
        let layout = Layout::fit(w.viewport_size(), p.text_size());
        let icon_only = id == Control::Mute || (layout.icons && matches!(id, Control::Power | Control::Lock));
        let row = div()
            .id(SharedString::from(format!("quick-{id:?}")))
            .track_focus(&handle)
            .role(if toggle.is_some() { Role::Switch } else { Role::Button })
            .aria_label(name)
            .aria_disabled(disabled)
            .when_some(toggle, |d, enabled| {
                d.aria_toggled(if enabled { Toggled::True } else { Toggled::False })
            })
            .flex()
            .items_center()
            .flex_none()
            .rounded(px(7.))
            .gap(px(if layout.compact { 4. } else { 7. }))
            .h(px(layout.action))
            .px(px(if layout.compact { 5. } else { 7. }))
            .when(disabled, |d| d.opacity(0.65))
            .when(!disabled, Styled::cursor_pointer)
            .when(!disabled && w.is_window_hovered(), |d| {
                d.hover(move |style| style.bg(rgba((p.text << 8) | 0x12)))
            })
            .when(handle.is_focused(w) && w.last_input_was_keyboard(), |d| {
                focus_ring(d, p.ui)
            })
            .child(p.icon(
                id.icon(status),
                if id == Control::Mute && status.audio.muted {
                    signal(p.ui)
                } else {
                    p.text
                },
                16.,
            ))
            .when(icon_only, |d| hint(d, name.into(), p))
            .when(!icon_only, |d| d.child(div().flex_none().child(name)))
            .when_some(toggle, |d, on| {
                let pending = self.pending(cx).filter(|change| change.control() == id);
                let state = if let Some(ref change) = pending {
                    change.progress().into()
                } else if id == Control::Wifi && on {
                    status
                        .wifi
                        .ssid
                        .clone()
                        .filter(|name| !name.trim().is_empty())
                        .unwrap_or_else(|| "On".into())
                } else if on {
                    "On".into()
                } else {
                    "Off".into()
                };
                let caption = match pending {
                    Some(Change::Microphone) if layout.compact => "Updating…".to_owned(),
                    _ => state.replace(['\r', '\n'], " "),
                };
                d.aria_description(state.clone())
                    .child(
                        div()
                            .id(SharedString::from(format!("quick-device-state-{id:?}")))
                            .when(pending.is_some(), |d| d.role(Role::Status).aria_label(state.clone()))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_right()
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .child(caption),
                    )
                    .when(!layout.icons || pending.is_none(), |d| d.child(toggle_pill(on, p.ui)))
            });
        let weak = cx.weak_entity();
        bind_activate(row, !disabled, move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.activate(id, window, cx));
        })
    }
}

impl QuickSettingsPopover {
    fn level_row(&mut self, level: Level, w: &Window, cx: &mut Context<Self>) -> Div {
        let model = self.model.read(cx);
        let status = &model.quick_status;
        let p = model.palette();
        let percent = self.percent(level, status, cx);
        let volume = level == Level::Volume;
        let muted = volume && status.audio.muted;
        let layout = Layout::fit(w.viewport_size(), p.text_size());
        let button = px(layout.step);
        let pending = self
            .pending(cx)
            .filter(|change| change.control().row() == Control::Level(level));
        let failed = self
            .error
            .as_ref()
            .filter(|change| layout.compact && change.control().row() == Control::Level(level));
        let feedback = layout.compact && (pending.is_some() || failed.is_some());
        div()
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(if layout.compact { 2. } else { 7. }))
                    .gap(px(if layout.compact { 5. } else { 10. }))
                    .when(!feedback, |d| {
                        d.child(
                            div()
                                .flex_none()
                                .font_weight(p.interface.emphasis())
                                .child(level.name()),
                        )
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("quick-level-status-{level:?}")))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .map(|d| match (pending, failed) {
                                (Some(request), _) => d
                                    .role(Role::Status)
                                    .aria_label(request.progress())
                                    .child(request.progress()),
                                (_, Some(request)) => d
                                    .role(Role::Alert)
                                    .aria_label(request.failure())
                                    .text_color(rgb(p.danger()))
                                    .child(request.short_failure()),
                                _ if volume && !(layout.icons && muted) => {
                                    d.child(status.audio.sink_name.replace(['\r', '\n'], " "))
                                }
                                _ => d,
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(|| format!("{} readout", level.name()))
                            .text_color(rgb(if muted { p.muted } else { p.text }))
                            .whitespace_nowrap()
                            .child(if muted && !feedback {
                                format!("Muted · {percent}%")
                            } else {
                                format!("{percent}%")
                            }),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(if layout.compact { 4. } else { 8. }))
                    .map(|d| {
                        if volume {
                            d.child(self.action(Control::Mute, w, cx).size(button).justify_center())
                        } else {
                            d.child(div().flex().size(button).items_center().justify_center().child(p.icon(
                                Icon::Brightness,
                                p.text,
                                16.,
                            )))
                        }
                    })
                    .child(self.slider(level, w, cx)),
            )
    }

    fn scale_step_button(
        &mut self,
        id: Control,
        glyph: &'static str,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let handle = self.controls.handle(id, cx);
        let model = self.model.read(cx);
        let status = &model.quick_status;
        let p = model.palette();
        let disabled = self.disabled(id, cx);
        let name = id.name(status);
        let layout = Layout::fit(w.viewport_size(), p.text_size());
        let side = px(layout.step);
        let button = div()
            .id(SharedString::from(format!("quick-{id:?}")))
            .track_focus(&handle)
            .role(Role::Button)
            .aria_label(name)
            .aria_disabled(disabled)
            .flex()
            .items_center()
            .justify_center()
            .flex_none()
            .size(side)
            .rounded(px(7.))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.line))
            .font_weight(p.interface.emphasis())
            .text_size(p.interface.px(14.))
            .text_color(rgb(p.text))
            .when(disabled, |d| d.opacity(0.45))
            .when(!disabled, Styled::cursor_pointer)
            .when(!disabled && w.is_window_hovered(), |d| {
                d.hover(move |style| style.bg(rgba((p.text << 8) | 0x12)))
            })
            .when(handle.is_focused(w) && w.last_input_was_keyboard(), |d| {
                focus_ring(d, p.ui)
            })
            .child(glyph);
        let weak = cx.weak_entity();
        bind_activate(button, !disabled, move |window, cx| {
            let _ = weak.update(cx, |this, cx| this.activate(id, window, cx));
        })
    }

    fn display_scale_row(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let status = self.model.read(cx).quick_status.clone();
        let Some(target) = self.resolve_target_output(&status, w, cx).cloned() else {
            return div().id("quick-display-scale-empty");
        };
        let percent = scale_120_to_percent(self.display_scale_120(&target.name, &status, cx));
        let many = status.display_scale.outputs.len() > 1;
        let row = StepRow {
            id: "quick-display-scale",
            label: "Display Scale",
            detail: many.then(|| target.name.replace(['\r', '\n'], " ")),
            readout: format!("{percent}%"),
            fraction: ((percent.saturating_sub(100)) as f32 / 200.).clamp(0., 1.),
            icon: Icon::Display,
            down: Control::DisplayScaleDown,
            up: Control::DisplayScaleUp,
        };
        self.step_row(row, w, cx)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let steps = input::accumulate_wheel_step(&mut this.scale_wheel_accum, event.delta);
                if steps != 0 {
                    this.step_display_scale(steps, window, cx);
                }
                cx.stop_propagation();
            }))
    }

    fn text_size_row(&mut self, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let size = self.text_size(cx);
        let row = StepRow {
            id: "quick-text-size",
            label: "Text Size",
            detail: None,
            readout: size.to_string(),
            fraction: size.fraction(),
            icon: Icon::Text,
            down: Control::TextSizeDown,
            up: Control::TextSizeUp,
        };
        self.step_row(row, w, cx)
            .on_scroll(cx.listener(|this, event: &ScrollEvent, window, cx| {
                let steps = input::accumulate_wheel_step(&mut this.text_wheel_accum, event.delta);
                if steps != 0 {
                    this.step_text_size(steps, window, cx);
                }
                cx.stop_propagation();
            }))
    }

    fn step_row(&mut self, row: StepRow, w: &Window, cx: &mut Context<Self>) -> Stateful<Div> {
        let p = self.model.read(cx).palette();
        let layout = Layout::fit(w.viewport_size(), p.text_size());
        let button = px(layout.step);
        let pending = self.pending(cx).filter(|change| change.control().row() == row.down);
        let failed = self
            .error
            .as_ref()
            .filter(|change| layout.compact && change.control().row() == row.down);
        let feedback = layout.compact && (pending.is_some() || failed.is_some());
        let bar_color = signal(p.ui);
        let readout = format!("{} readout", row.label);
        div()
            .id(row.id)
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .px(px(if layout.compact { 2. } else { 7. }))
                    .gap(px(if layout.compact { 5. } else { 10. }))
                    .when(!feedback, |d| {
                        d.child(div().flex_none().font_weight(p.interface.emphasis()).child(row.label))
                    })
                    .child(
                        div()
                            .id(SharedString::from(format!("{}-status", row.id)))
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_size(p.interface.px(12.))
                            .text_color(rgb(p.muted))
                            .map(|d| match (&pending, failed) {
                                (Some(request), _) => d
                                    .role(Role::Status)
                                    .aria_label(request.progress())
                                    .child(request.progress()),
                                (_, Some(request)) => d
                                    .role(Role::Alert)
                                    .aria_label(request.failure())
                                    .text_color(rgb(p.danger()))
                                    .child(request.short_failure()),
                                _ => d.children(row.detail),
                            }),
                    )
                    .child(
                        div()
                            .flex_none()
                            .debug_selector(move || readout)
                            .text_color(rgb(p.text))
                            .whitespace_nowrap()
                            .child(row.readout),
                    ),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(if layout.compact { 4. } else { 8. }))
                    .child(
                        div()
                            .flex()
                            .size(button)
                            .items_center()
                            .justify_center()
                            .child(p.icon(row.icon, p.text, 16.)),
                    )
                    .child(self.scale_step_button(row.down, "\u{2212}", w, cx))
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(24.))
                            .h(px(5.))
                            .rounded_full()
                            .overflow_hidden()
                            .bg(rgba((p.text << 8) | 0x35))
                            .child(
                                div()
                                    .h_full()
                                    .w(relative(row.fraction))
                                    .rounded_full()
                                    .bg(rgb(bar_color)),
                            ),
                    )
                    .child(self.scale_step_button(row.up, "+", w, cx)),
            )
    }

    fn unavailable(status: &QuickStatus, p: Palette, layout: &Layout) -> Option<Div> {
        let mut missing = Vec::new();
        let mut brief = Vec::new();
        if !status.audio.available {
            missing.push("Audio output");
            brief.push(if status.audio.mic_available { "output" } else { "audio" });
        }
        if !status.audio.mic_available {
            missing.push("Microphone");
            if status.audio.available {
                brief.push("mic");
            }
        }
        if !status.wifi.available {
            missing.push("Wi-Fi");
            brief.push("Wi-Fi");
        }
        if !status.bluetooth.available {
            missing.push("Bluetooth");
            brief.push("Bluetooth");
        }
        let (last, others) = missing.split_last()?;
        let message = if others.is_empty() {
            format!("{last} unavailable")
        } else {
            format!("{} and {last} unavailable", others.join(", "))
        };
        let text = if layout.compact {
            let (last, others) = brief.split_last()?;
            if others.is_empty() {
                format!("No {last}")
            } else {
                format!("No {} or {last}", others.join(", "))
            }
        } else {
            message.clone()
        };
        Some(
            div()
                .px(px(if layout.compact { 3. } else { 7. }))
                .when(!layout.compact, |d| d.py(px(3.)))
                .text_size(p.interface.px(12.))
                .text_color(rgb(p.muted))
                .child(
                    div()
                        .id("quick-unavailable")
                        .role(Role::Status)
                        .aria_label(message)
                        .child(text),
                ),
        )
    }

    fn rows(&mut self, status: &QuickStatus, p: Palette, w: &Window, cx: &mut Context<Self>) -> Vec<Div> {
        let layout = Layout::fit(w.viewport_size(), p.text_size());
        let mut rows = Vec::new();
        let order = self.order(status);
        let target = if std::mem::take(&mut self.reveal) {
            order
                .iter()
                .find(|id| self.controls.get(id).is_some_and(|focus| focus.is_focused(w)))
                .map(|id| id.row())
        } else {
            None
        };
        for id in order {
            let row = match id {
                Control::Lock | Control::Mute | Control::DisplayScaleUp | Control::TextSizeUp => continue,
                Control::Power | Control::Back => {
                    if target == Some(id) {
                        self.scroll.handle.scroll_to_item(0);
                    }
                    continue;
                }
                Control::DisplayScaleDown => self.display_scale_row(w, cx).into_any_element(),
                Control::TextSizeDown => self.text_size_row(w, cx).into_any_element(),
                Control::Settings => {
                    match self.devices {
                        DeviceRead::Ready => rows.extend(Self::unavailable(status, p, &layout)),
                        checking => {
                            let (role, message, ink) = if checking == DeviceRead::Failed {
                                (
                                    Role::Alert,
                                    "Couldn’t check devices. Reopen Quick Settings to try again.",
                                    p.danger(),
                                )
                            } else {
                                (Role::Status, "Checking devices…", p.muted)
                            };
                            let text = if layout.compact && checking == DeviceRead::Failed {
                                "Device check failed. Reopen."
                            } else {
                                message
                            };
                            rows.push(
                                div()
                                    .px(px(if layout.compact { 3. } else { 7. }))
                                    .text_size(p.interface.px(12.))
                                    .text_color(rgb(ink))
                                    .child(div().id("quick-reading").role(role).aria_label(message).child(text)),
                            );
                        }
                    }
                    self.action(id, w, cx)
                        .bg(rgb(p.surface))
                        .child(div().flex_1())
                        .child(p.icon(Icon::ChevronRight, p.muted, 14.))
                        .into_any_element()
                }
                Control::Level(level) => self.level_row(level, w, cx).into_any_element(),
                Control::Suspend | Control::Reboot | Control::Off => self
                    .action(id, w, cx)
                    .child(div().flex_1())
                    .child(p.icon(Icon::ChevronRight, p.muted, 13.))
                    .into_any_element(),
                _ => self.action(id, w, cx).into_any_element(),
            };
            if target == Some(id) {
                self.scroll.handle.scroll_to_item(rows.len());
            }
            let error = self.error.as_ref().filter(|request| {
                request.control().row() == id
                    && !(layout.compact
                        && matches!(
                            id,
                            Control::Level(_) | Control::DisplayScaleDown | Control::TextSizeDown
                        ))
            });
            rows.push(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    .child(row)
                    .when_some(error, |d, request| {
                        let message = request.failure();
                        d.child(
                            div()
                                .id(SharedString::from(format!("quick-error-{id:?}")))
                                .role(Role::Alert)
                                .aria_label(message)
                                .px(px(7.))
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.danger()))
                                .child(if layout.compact {
                                    request.short_failure()
                                } else {
                                    message
                                }),
                        )
                    }),
            );
        }
        rows
    }
}

impl Render for QuickSettingsPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let p = model.palette();
        let status = model.quick_status.clone();
        if status.display_scale.available()
            && self
                .target_output
                .as_deref()
                .is_none_or(|name| status.display_scale.scale_of(name).is_none())
        {
            self.target_output = self
                .resolve_target_output(&status, window, cx)
                .map(|output| output.name.clone());
        }
        let order = self.order(&status);
        self.controls.retain(|id| order.contains(id));
        if let Some(drag) = self.drag
            && !order.contains(&Control::Level(drag.level))
        {
            self.drag = None;
        }
        if !self.focus.is_focused(window)
            && !order
                .iter()
                .any(|id| self.controls.get(id).is_some_and(|h| h.is_focused(window)))
        {
            window.focus(&self.focus, cx);
        }
        let viewport = window.viewport_size();
        let layout = Layout::fit(viewport, p.text_size());
        let title = if self.power { "Power" } else { "Quick Settings" };
        let mut header = div().flex_none().flex().items_center().gap(px(2.)).child(
            div()
                .id("quick-settings-heading")
                .role(Role::Heading)
                .aria_label(title)
                .flex_1()
                .min_w_0()
                .truncate()
                .pl(px(if layout.compact { 4. } else { 7. }))
                .debug_selector(|| "Quick Settings heading".into())
                .font_weight(FontWeight::BOLD)
                .text_size(p.interface.px(if layout.compact { 13. } else { 15. }))
                .child(title),
        );
        if self.power {
            header = header.child(self.action(Control::Back, window, cx));
        } else {
            header = header.child(self.action(Control::Lock, window, cx)).child(
                self.action(Control::Power, window, cx)
                    .child(p.icon(Icon::ChevronDown, p.muted, 12.)),
            );
        }
        if self.viewport != viewport {
            self.viewport = viewport;
            self.scroll.release();
            self.drag = None;
            self.reveal = true;
        }
        let rows = self.rows(&status, p, window, cx);
        let content = div()
            .id("quick-settings-controls")
            .flex()
            .flex_col()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&self.scroll.handle)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, w, cx| {
                if this.scroll.handle.max_offset().y > px(0.) {
                    this.drag = None;
                    this.scroll.release();
                    this.scroll.scrolled = true;
                    w.focus(&this.focus, cx);
                    cx.notify();
                }
            }))
            .children(
                rows.into_iter()
                    .map(|row| div().flex_none().flex().flex_col().p(px(layout.inset)).child(row)),
            );
        let panel = div()
            .id("quick-settings-panel")
            .debug_selector(|| "Quick Settings panel".into())
            .w((viewport.width - px(layout.side * 2.)).clamp(px(1.), px(layout.width)))
            .max_h((viewport.height - px(layout.bar + layout.top * 2.)).max(px(40.)))
            .p(px(layout.pad))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.22)))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(13.))
            .line_height(px(layout.line))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().flex_none().p(px(layout.inset)).child(header))
            .child(self.scroll.area(content, p, cx));
        div()
            .id("quick-settings-backdrop")
            .key_context("QuickSettings")
            .track_focus(&self.focus)
            .size_full()
            .pt(px(layout.bar + layout.top))
            .pr(px(layout.side))
            .flex()
            .items_start()
            .justify_end()
            .font(p.interface.font())
            .on_action(cx.listener(Self::escape))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_move(cx.listener(Self::move_drag))
            .capture_any_mouse_up(cx.listener(Self::release_drag))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::release_drag))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}
