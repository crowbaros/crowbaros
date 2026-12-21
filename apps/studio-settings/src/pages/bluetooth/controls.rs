use super::{
    BluetoothPage,
    action::{Action, same_actions, same_adapter, same_device},
    section,
};
use crate::{
    Settings,
    bluetooth::{BluetoothAdapter, BluetoothDevice, BluetoothState},
    layout::{self, Layout},
    pages::{
        choices,
        common::{PageAction, device_button, reveal_group, tab_focus},
    },
    theme::Palette,
};
use crowbar_ui::{TEXT_BODY, TEXT_SUPPORTING};
use gpui::{Context, Div, FocusHandle, Role, Stateful, Window, div, prelude::*, px, rgb};

pub(super) struct Row {
    device: BluetoothDevice,
    trigger: FocusHandle,
    primary: FocusHandle,
    forget: FocusHandle,
}

impl Row {
    fn new(device: &BluetoothDevice, cx: &mut Context<Settings>) -> Self {
        Self {
            device: device.clone(),
            trigger: tab_focus(cx),
            primary: tab_focus(cx),
            forget: tab_focus(cx),
        }
    }

    pub(super) fn focused(&self, w: &Window) -> bool {
        self.trigger.is_focused(w) || self.primary.is_focused(w) || self.forget.is_focused(w)
    }

    fn update(&mut self, device: &BluetoothDevice, w: &mut Window, cx: &mut Context<Settings>) {
        if !same_actions(&self.device, device) {
            if self.focused(w) {
                w.focus(&self.trigger, cx);
            }
            self.primary = tab_focus(cx);
            self.forget = tab_focus(cx);
        }
        self.device.clone_from(device);
    }
}

impl BluetoothPage {
    pub(super) fn prepare_controls(&mut self, w: &mut Window, fallback: &FocusHandle, cx: &mut Context<Settings>) {
        let (adapter, devices) = match self.state.async_state.value() {
            Some(BluetoothState::Available { adapter, devices }) => (Some(adapter), devices.as_slice()),
            _ => (None, &[][..]),
        };
        let replaced = match (&self.adapter, adapter) {
            (Some(old), Some(next)) => !same_adapter(old, next),
            (None, None) => false,
            _ => true,
        };
        let powered = adapter.is_some_and(|a| a.powered);
        if replaced {
            if self.scan_focus.is_focused(w) || self.power_focus.is_focused(w) {
                w.focus(fallback, cx);
            }
            self.scan_focus = tab_focus(cx);
            self.power_focus = tab_focus(cx);
        } else if !powered && self.scan_focus.is_focused(w) {
            w.focus(fallback, cx);
        }
        let mut old = std::mem::take(&mut self.rows);
        if let Some(adapter) = adapter.filter(|a| a.powered) {
            for device in devices.iter().filter(|d| d.adapter_path == adapter.path) {
                let row = if !replaced && let Some(index) = old.iter().position(|r| same_device(&r.device, device)) {
                    let mut row = old.swap_remove(index);
                    row.update(device, w, cx);
                    row
                } else {
                    Row::new(device, cx)
                };
                self.rows.push(row);
            }
        }
        if old.iter().any(|row| row.focused(w)) {
            w.focus(fallback, cx);
        }
        if self
            .expanded
            .as_ref()
            .is_some_and(|focus| !self.rows.iter().any(|row| row.trigger == *focus))
        {
            self.expanded = None;
        }
        self.adapter = adapter.cloned();
    }

    pub(super) fn collapse(&mut self, w: &mut Window, cx: &mut Context<Settings>) -> bool {
        let Some(trigger) = self.expanded.take() else {
            return false;
        };
        w.focus(&trigger, cx);
        cx.notify();
        true
    }

    pub(super) fn devices_card(
        &self,
        adapter: &BluetoothAdapter,
        p: Palette,
        w: &Window,
        cx: &Context<Settings>,
    ) -> Div {
        let section = section(p, w);
        let compact = Layout::fit(w) == Layout::Compact;
        if self.rows.is_empty() {
            let message = if !adapter.powered {
                "Turn on Bluetooth to see devices."
            } else if adapter.discovering && compact {
                "Choose Refresh to see nearby devices."
            } else if adapter.discovering {
                "No devices found yet."
            } else {
                "No devices found. Choose Scan to look nearby."
            };
            return section.child(
                div()
                    .id("bluetooth-devices-status")
                    .role(Role::Status)
                    .aria_label(message)
                    .text_size(p.interface.px(TEXT_BODY))
                    .text_color(rgb(p.muted))
                    .child(message),
            );
        }
        let ui = Controls {
            p,
            w,
            cx,
            enabled: !self.state.async_state.is_in_flight(),
        };
        section
            .when(adapter.discovering && compact && !Layout::short(w), |d| {
                d.child(
                    div()
                        .text_size(p.interface.px(TEXT_BODY))
                        .text_color(rgb(p.muted))
                        .child("Choose Refresh to check for new devices."),
                )
            })
            .child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap(px(if Layout::short(w) { 2. } else { 4. }))
                    .children(self.rows.iter().map(|row| {
                        let duplicate = self
                            .rows
                            .iter()
                            .any(|other| other.trigger != row.trigger && other.device.name == row.device.name);
                        ui.device(row, self.expanded.as_ref() == Some(&row.trigger), duplicate)
                    })),
            )
    }
}

struct Controls<'a> {
    p: Palette,
    w: &'a Window,
    cx: &'a Context<'a, Settings>,
    enabled: bool,
}

impl Controls<'_> {
    fn button(
        &self,
        focus: &FocusHandle,
        caption: &'static str,
        label: String,
        primary: bool,
        action: Action,
    ) -> Stateful<Div> {
        device_button(
            PageAction {
                id: focus.into(),
                focus,
                label: caption.into(),
                p: self.p,
                primary,
                enabled: self.enabled,
            },
            self.w,
            self.cx,
            move |this, _, cx| {
                this.pages.bluetooth.mutate_bluetooth(action.clone(), cx);
            },
        )
        .aria_label(label)
    }

    fn title(&self, name: &str, open: bool, detail_lines: usize, space: f32) -> Div {
        let short = Layout::short(self.w);
        let title = name.to_owned();
        div()
            .debug_selector(move || title)
            .font_weight(self.p.interface.emphasis())
            .when(short, |d| d.text_size(self.p.interface.px(TEXT_SUPPORTING)))
            .when(open && Layout::fit(self.w) == Layout::Compact, |d| {
                let (controls, line_height) = if short { (28., 13.) } else { (34., 15.) };
                let lines = ((space - controls) / line_height) as usize;
                match lines.saturating_sub(detail_lines) {
                    0 | 1 => d.truncate().text_ellipsis_middle(),
                    count => d.line_clamp(count).text_ellipsis(),
                }
            })
            .child(name.to_owned())
    }

    fn device(&self, row: &Row, open: bool, duplicate: bool) -> Div {
        let Self { p, w, cx, enabled } = *self;
        let device = &row.device;
        let short = Layout::short(w);
        let wide = w.viewport_size().width >= px(456.);
        let name = if duplicate && !device.address.is_empty() {
            format!("{} · {}", device.name, device.address)
        } else {
            device.name.clone()
        };
        let state = match device.battery_percentage {
            Some(level) => format!("{} · {level}% battery", device.status_label()),
            None => device.status_label().to_owned(),
        };
        let description = if duplicate || device.address.is_empty() {
            state.clone()
        } else {
            format!("{state} · {}", device.address)
        };
        let show_address = (!short || duplicate) && !device.address.is_empty() && device.address != device.name;
        let space = (Layout::height(w) - Layout::PAGE_BAR - Layout::ACTIONS).max(0.);
        let detail_lines = usize::from(show_address) + usize::from(!wide);
        let address = device.address.clone();
        let info = state.clone();
        let trigger = choices::control(&row.trigger, p, w, enabled)
            .role(Role::Button)
            .aria_label(name.clone())
            .aria_description(description)
            .aria_expanded(open)
            .px(px(4.))
            .py(px(2.))
            .line_height(p.interface.line(15.))
            .when(short, |d| {
                d.min_h(p.grow(30.))
                    .line_height(p.interface.line(13.))
                    .py_0()
                    .px(px(2.))
                    .gap(px(2.))
            })
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .flex_1()
                    .when(wide, |d| d.items_center().gap_2())
                    .when(!wide, gpui::Styled::flex_col)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .when(wide, gpui::Styled::flex_1)
                            .child(self.title(&device.name, open, detail_lines, space))
                            .when(show_address, |d| {
                                d.child(
                                    div()
                                        .debug_selector(move || address)
                                        .text_size(p.mono.px(TEXT_SUPPORTING))
                                        .font(p.mono.font())
                                        .text_color(rgb(p.muted))
                                        .child(device.address.clone()),
                                )
                            }),
                    )
                    .child(
                        div()
                            .debug_selector(move || info)
                            .text_size(p.interface.px(TEXT_SUPPORTING))
                            .text_color(rgb(p.muted))
                            .child(state),
                    ),
            )
            .child(layout::disclosure(p, open));
        let focus = row.trigger.clone();
        let trigger = choices::activate(trigger, enabled, cx, move |this, w, cx| {
            w.focus(&focus, cx);
            this.pages.bluetooth.expanded = (!open).then(|| focus.clone());
            this.navigation.reveal = true;
            this.navigation.browsing = false;
            cx.notify();
        });
        let group = div().flex().flex_col().gap(px(2.)).min_w_0().child(trigger);
        if !open {
            return group;
        }
        let primary = if device.connected {
            self.button(
                &row.primary,
                "Disconnect",
                format!("Disconnect {name}"),
                false,
                Action::Disconnect(device.clone()),
            )
        } else if device.paired {
            self.button(
                &row.primary,
                "Connect",
                format!("Connect to {name}"),
                true,
                Action::Connect(device.clone()),
            )
        } else {
            self.button(
                &row.primary,
                "Pair",
                format!("Pair with {name}"),
                true,
                Action::Pair(device.clone()),
            )
        };
        let actions = div()
            .debug_selector(|| "Device actions".into())
            .flex()
            .gap_1()
            .items_center()
            .min_w_0()
            .child(primary)
            .when(device.paired, |d| {
                d.child(self.button(
                    &row.forget,
                    "Forget",
                    format!("Forget {name}"),
                    false,
                    Action::Forget(device.clone()),
                ))
            });
        reveal_group(
            group
                .debug_selector(|| "Selected Bluetooth device".into())
                .when(short, |d| d.min_h(px(space)).justify_center())
                .child(actions),
            row.focused(w),
            cx,
        )
    }
}
