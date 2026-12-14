// SPDX-License-Identifier: MIT
#[cfg(test)]
mod tests;

use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{prelude::*, *};

use crate::{
    compositor,
    drawer::{bar_mark_asset, put_agent_surface_away},
    icons::app_icon,
    launcher,
    model::{
        ActivePopover, LAUNCH_PULSE, Model, Popover, activate_app, clear_active_popover_if, close_active_popover,
        close_window, focus_window, launch_app, minimize_window, move_app, pin_app, quit_app, unpin_app,
    },
    theme,
    ui::{Close, DOCK_HEIGHT, DOCK_LAYER_HEIGHT, DOCK_WIDTH, icon, layer},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockPinState {
    Idle,
    Minimized { attention: bool },
    Running { attention: bool },
    Focused { attention: bool },
}

/// How an app in the dock shows: idle, all-minimized, running, or with the
/// keyboard in one of its windows, and whether one of them wants attention.
pub(crate) fn dock_pin_state(windows: &[&compositor::Client], active: &compositor::Client) -> DockPinState {
    if windows.is_empty() {
        return DockPinState::Idle;
    }
    let attention = windows.iter().any(|c| c.attention);
    if !active.address.is_empty() && windows.iter().any(|c| !c.minimized && c.address == active.address) {
        DockPinState::Focused { attention }
    } else if windows.iter().all(|c| c.minimized) {
        DockPinState::Minimized { attention }
    } else {
        DockPinState::Running { attention }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Target {
    Applications,
    App(String),
    Window(String),
    Overflow,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hover {
    target: Target,
    offset: f32,
}

impl Hover {
    fn label(&self, model: &Model, shelf: &[crate::dock::ShelfEntry], fit: DockFit) -> Option<String> {
        let slots = &model.dock.slots;
        let count = crate::dock::shelf_slot_count(shelf.len());
        let (visible, overflow) = crate::dock::shelf_split(shelf);
        let app_offset = |index| slot_offset_with_shelf(slots.len(), count, index, fit);
        let shelf_offset = |index| shelf_slot_offset(slots.len(), count, index, fit);
        let (offset, text) = match &self.target {
            Target::Applications => (app_offset(0), "Applications".into()),
            Target::App(id) => {
                let index = slots.iter().position(|slot| slot == id)?;
                let app = model.apps.iter().find(|app| &app.id == id)?;
                (app_offset(index + 1), app.name.clone())
            }
            Target::Window(address) => {
                let index = visible.iter().position(|entry| &entry.address == address)?;
                (shelf_offset(index), visible[index].tooltip.clone())
            }
            Target::Overflow if !overflow.is_empty() => (
                shelf_offset(visible.len()),
                format!("{} more minimized", overflow.len()),
            ),
            Target::Overflow => return None,
        };
        ((offset - self.offset).abs() < 0.5).then_some(text)
    }
}

pub(crate) struct Dock {
    pub(crate) model: Entity<Model>,
    pub(crate) hovered: Option<Hover>,
    /// The width the dock's layer was last asked to take.
    pub(crate) width: f32,
    /// Whether the dock has drawn a frame, so the compositor has configured
    /// its layer. A layer resized before then is placed at its first size.
    pub(crate) drawn: bool,
    /// The redraw that steps the pulses of apps started from the dock.
    pub(crate) pulse_redraw: Option<Task<()>>,
}

const PULSE_LOOP: std::time::Duration = std::time::Duration::from_millis(1200);
const PULSE_STEP: std::time::Duration = std::time::Duration::from_millis(125);

/// The opacity of an app's icon `elapsed` after it was started from the
/// dock, or `None` once its pulse is over. It breathes between 30% and full
/// on a 1.2 s loop, and changes only at each eighth of a second.
pub(crate) fn launch_pulse_opacity(elapsed: std::time::Duration) -> Option<f32> {
    if elapsed >= LAUNCH_PULSE {
        return None;
    }
    let step = PULSE_STEP.as_millis();
    let stepped = elapsed.as_millis() / step * step;
    let delta = (stepped % PULSE_LOOP.as_millis()) as f32 / PULSE_LOOP.as_millis() as f32;
    Some(pulsating_between(0.3, 1.)(delta))
}

/// How long the dock waits before it draws its pulses again, given how long
/// ago each app that pulses was started, or `None` when none pulses. The
/// oldest pulse keeps the beat, so the dock draws once a step however many
/// apps pulse.
pub(crate) fn pulse_redraw_in(elapsed: impl IntoIterator<Item = std::time::Duration>) -> Option<std::time::Duration> {
    let oldest = elapsed.into_iter().filter(|e| *e < LAUNCH_PULSE).max()?;
    let step = PULSE_STEP.as_nanos();
    let wait = step - oldest.as_nanos() % step;
    Some(std::time::Duration::from_nanos(u64::try_from(wait).unwrap_or(u64::MAX)))
}

/// Each slot's width and the gap between slots.
const SLOT_WIDTH: f32 = 36.;
const SLOT_GAP: f32 = 4.;
/// The dock's padding and border, each side, around its slots.
const DOCK_INSET: f32 = 6.;
const SHELF_INSET: f32 = 5.;

/// The least a slot shrinks to on a narrow display.
const MIN_SLOT_WIDTH: f32 = 20.;
/// What the dock leaves of its display on each side.
const DOCK_MARGIN: f32 = 8.;

/// How big the dock's slots are: full size, or smaller on a display too
/// narrow for all of them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct DockFit {
    pub(crate) slot: f32,
    pub(crate) gap: f32,
}

impl DockFit {
    /// How big an app's icon is in a slot of this size.
    pub(crate) fn icon(self) -> f32 {
        (20. * self.slot / SLOT_WIDTH).round()
    }
}

/// The slots' size for `slots` apps besides Applications and `shelf_slots`
/// minimized shelf slots on a display of `display_width`, or full size where
/// its width is not known.
pub(crate) fn dock_fit_with_shelf(slots: usize, shelf_slots: usize, display_width: Option<f32>) -> DockFit {
    let full = DockFit {
        slot: SLOT_WIDTH,
        gap: SLOT_GAP,
    };
    let Some(display) = display_width else {
        return full;
    };
    let room = display - 2. * (DOCK_MARGIN + DOCK_INSET);
    let divider = if shelf_slots > 0 { SHELF_INSET } else { 0. };
    let total_slots = (1 + slots + shelf_slots) as f32;
    let gaps = if shelf_slots > 0 {
        (1 + slots + shelf_slots) as f32
    } else {
        slots as f32
    };
    let needed = total_slots * SLOT_WIDTH + gaps * SLOT_GAP + divider;
    if needed <= room {
        return full;
    }
    let scale = ((room - divider) / (needed - divider)).clamp(MIN_SLOT_WIDTH / SLOT_WIDTH, 1.);
    DockFit {
        slot: (SLOT_WIDTH * scale).floor(),
        gap: (SLOT_GAP * scale).floor(),
    }
}

/// The slots' size for `slots` apps besides Applications on a display of
/// `display_width`, or full size where its width is not known.
#[cfg(test)]
pub(crate) fn dock_fit(slots: usize, display_width: Option<f32>) -> DockFit {
    dock_fit_with_shelf(slots, 0, display_width)
}

/// How wide the dock's pill is with `slots` apps besides Applications and
/// `shelf_slots` minimized shelf slots.
pub(crate) fn dock_pill_width_with_shelf(slots: usize, shelf_slots: usize, fit: DockFit) -> f32 {
    let total_slots = (1 + slots + shelf_slots) as f32;
    let (gaps, divider) = if shelf_slots > 0 {
        ((1 + slots + shelf_slots) as f32, SHELF_INSET)
    } else {
        (slots as f32, 0.)
    };
    total_slots * fit.slot + gaps * fit.gap + divider + 2. * DOCK_INSET
}

/// How wide the dock's pill is with `slots` apps besides Applications.
#[cfg(test)]
pub(crate) fn dock_pill_width(slots: usize, fit: DockFit) -> f32 {
    dock_pill_width_with_shelf(slots, 0, fit)
}

/// How wide the dock's layer is with `shelf_slots` minimized shelf slots, with
/// room either side for the name of the item under the pointer, and no wider
/// than its display.
pub(crate) fn dock_layer_width_with_shelf(slots: usize, shelf_slots: usize, display_width: Option<f32>) -> f32 {
    let fit = dock_fit_with_shelf(slots, shelf_slots, display_width);
    let width = (dock_pill_width_with_shelf(slots, shelf_slots, fit) + 120.).max(DOCK_WIDTH);
    display_width.map_or(width, |display| width.min(display))
}

/// How wide the dock's layer is, with room either side for the name of the
/// app under the pointer, and no wider than its display.
pub(crate) fn dock_layer_width(slots: usize, display_width: Option<f32>) -> f32 {
    dock_layer_width_with_shelf(slots, 0, display_width)
}

/// How far the centre of app slot `index` (Applications is 0) is from the
/// centre of the dock when `shelf_slots` shelf slots are present.
pub(crate) fn slot_offset_with_shelf(slots: usize, shelf_slots: usize, index: usize, fit: DockFit) -> f32 {
    DOCK_INSET + index as f32 * (fit.slot + fit.gap) + fit.slot / 2.
        - dock_pill_width_with_shelf(slots, shelf_slots, fit) / 2.
}

/// How far the centre of slot `index` (Applications is 0) is from the
/// centre of the dock.
#[cfg(test)]
pub(crate) fn slot_offset(slots: usize, index: usize, fit: DockFit) -> f32 {
    slot_offset_with_shelf(slots, 0, index, fit)
}

/// How far the centre of minimized shelf slot `shelf_index` is from the centre
/// of the dock.
pub(crate) fn shelf_slot_offset(slots: usize, shelf_slots: usize, shelf_index: usize, fit: DockFit) -> f32 {
    let shelf_start = DOCK_INSET + (1 + slots) as f32 * (fit.slot + fit.gap) + SHELF_INSET + fit.gap;
    shelf_start + shelf_index as f32 * (fit.slot + fit.gap) + fit.slot / 2.
        - dock_pill_width_with_shelf(slots, shelf_slots, fit) / 2.
}

fn render_shelf_glyph(
    icon_kind: &crate::dock::ShelfIcon,
    apps: &[crate::catalog::AppEntry],
    icons: &crate::icons::Icons,
    mark: &ImageSource,
    color: u32,
    size: f32,
) -> AnyElement {
    match icon_kind {
        crate::dock::ShelfIcon::App(id) => match apps.iter().find(|a| a.id == *id) {
            Some(app) => app_icon(app, icons, color, size),
            None => icon("application", color, size).into_any_element(),
        },
        crate::dock::ShelfIcon::AgentMark => img(mark.clone())
            .size(px((size * 0.85).round()))
            .object_fit(ObjectFit::Contain)
            .into_any_element(),
        crate::dock::ShelfIcon::Generic => icon("application", color, size).into_any_element(),
    }
}

/// An app being dragged to another slot.
#[derive(Clone)]
pub(crate) struct DockDrag {
    id: String,
    icon: crate::catalog::AppEntry,
    icons: crate::icons::Icons,
    palette: theme::Palette,
}

impl Render for DockDrag {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.palette;
        div()
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(7.))
            .bg(rgb(p.surface))
            .border_1()
            .border_color(rgb(p.focus))
            .opacity(0.9)
            .child(app_icon(&self.icon, &self.icons, p.text, 20.))
    }
}

impl Render for Dock {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        if m.popover::<crate::appearance::switcher::ThemeSwitcher>().is_some() {
            self.hovered = None;
            return div().size_full();
        }
        let p = m.palette();
        let apps = m.apps.clone();
        let icons = m.icons.clone();
        let snapshot = m.snapshot.clone();
        let pins = m.dock.pins.clone();
        let slots = m.dock.slots.clone();
        let minimized_order = m.dock.minimized_order.clone();
        let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(&m.preferences).into()));
        let shelf_entries = crate::dock::minimized_shelf_entries(&pins, &apps, &minimized_order, &snapshot);
        let (visible_shelf, overflow_shelf) = crate::dock::shelf_split(&shelf_entries);
        let shelf_slots = crate::dock::shelf_slot_count(shelf_entries.len());
        let now = std::time::Instant::now();
        let pulses: std::collections::HashMap<String, std::time::Duration> = m
            .dock_launching
            .iter()
            .filter(|(id, (_, count))| crate::dock::windows_of(&pins, &apps, id, &snapshot).len() <= *count)
            .map(|(id, (at, _))| (id.clone(), now.saturating_duration_since(*at)))
            .collect();
        let menu_for = m.dock_menu_for.clone();

        let display_width = window
            .display(cx)
            .map(|display| f32::from(display.bounds().size.width))
            .filter(|width| *width >= 1.);
        let fit = dock_fit_with_shelf(slots.len(), shelf_slots, display_width);
        let width = dock_layer_width_with_shelf(slots.len(), shelf_slots, display_width);
        let tip = self.hovered.as_ref().and_then(|hover| {
            if m.active_popover.is_some() || cx.has_active_drag() || (width - self.width).abs() > 0.5 {
                return None;
            }
            Some((hover.label(m, &shelf_entries, fit)?, hover.offset))
        });
        if tip.is_none() {
            self.hovered = None;
        }
        let viewport = window.viewport_size();
        if !self.drawn {
            let dock = cx.entity();
            window.on_next_frame(move |_, cx| {
                dock.update(cx, |dock, cx| {
                    dock.drawn = true;
                    cx.notify();
                });
            });
        } else if (width - self.width).abs() > 0.5 {
            self.width = width;
            cx.defer_in(window, move |_, window, _| {
                window.resize(size(px(width), px(DOCK_LAYER_HEIGHT)));
            });
        }
        match pulse_redraw_in(pulses.values().copied()) {
            None => self.pulse_redraw = None,
            Some(wait) if self.pulse_redraw.is_none() => {
                self.pulse_redraw = Some(cx.spawn(async move |dock, cx| {
                    cx.background_executor().timer(wait).await;
                    let _ = dock.update(cx, |dock, cx| {
                        dock.pulse_redraw = None;
                        cx.notify();
                    });
                }));
            }
            Some(_) => {}
        }

        let slot_count = slots.len();
        let start = slot_offset_with_shelf(slot_count, shelf_slots, 0, fit);
        let applications = div()
            .id("dock-apps")
            .w(px(fit.slot))
            .h(px(32.))
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap(px(2.))
            .rounded(px(7.))
            .cursor_pointer()
            .hover(move |s| s.bg(rgb(p.surface)))
            .child(icon(
                "apps",
                if self.hovered.as_ref().is_some_and(|h| h.target == Target::Applications) {
                    p.text
                } else {
                    p.muted
                },
                20.,
            ))
            .child(div().h(px(4.)))
            .on_hover(
                cx.listener(move |this, entered: &bool, _, cx| this.hover(Target::Applications, start, *entered, cx)),
            )
            .drag_over::<DockDrag>(move |s, _, _, _| s.bg(rgb(p.surface)))
            .on_drop(cx.listener(|this, drag: &DockDrag, _, cx| move_app(&this.model, &drag.id, 0, cx)))
            .on_click(cx.listener(|this, _, _, cx| launcher::toggle(this.model.clone(), cx)));

        let app_slots =
            slots.into_iter().enumerate().filter_map(|(index, id)| {
                let app = apps.iter().find(|a| a.id == id)?.clone();
                let windows = crate::dock::windows_of(&pins, &apps, &id, &snapshot);
                let state = dock_pin_state(&windows, &snapshot.active);
                let pulse = pulses.get(&id).copied().and_then(launch_pulse_opacity);
                let is_focused = matches!(state, DockPinState::Focused { .. });
                let offset = slot_offset_with_shelf(slot_count, shelf_slots, index + 1, fit);
                let indicator = div()
                    .h(px(4.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .map(|slot| match state {
                        DockPinState::Focused { attention } => {
                            slot.child(div().w(px(12.)).h(px(2.)).rounded(px(1.)).bg(rgb(if attention {
                                p.accent
                            } else {
                                p.focus
                            })))
                        }
                        DockPinState::Running { attention: true } => {
                            slot.child(div().w(px(12.)).h(px(2.)).rounded(px(1.)).bg(rgb(p.accent)))
                        }
                        DockPinState::Running { attention: false } => {
                            slot.child(div().size(px(4.)).rounded_full().bg(rgb(p.muted)))
                        }
                        DockPinState::Minimized { attention } => slot.child(
                            div()
                                .size(px(4.))
                                .rounded_full()
                                .border_1()
                                .border_color(rgb(if attention { p.accent } else { p.muted })),
                        ),
                        DockPinState::Idle => slot,
                    });
                let glyph = div()
                    .size(px(fit.icon()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(app_icon(&app, &icons, p.text, fit.icon()));
                let glyph = glyph.when_some(pulse, Styled::opacity);
                let drag = DockDrag {
                    id: id.clone(),
                    icon: app.clone(),
                    icons: icons.clone(),
                    palette: p,
                };
                let (click_id, aux_id) = (id.clone(), id.clone());
                let target = Target::App(id.clone());
                Some(
                    div()
                        .id(SharedString::from(format!("dock-{id}")))
                        .w(px(fit.slot))
                        .h(px(32.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .when(is_focused || menu_for.as_deref() == Some(id.as_str()), |d| {
                            d.bg(rgb(p.surface))
                        })
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(glyph)
                        .child(indicator)
                        .on_hover(cx.listener(move |this, entered: &bool, _, cx| {
                            this.hover(target.clone(), offset, *entered, cx)
                        }))
                        .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                        .drag_over::<DockDrag>(move |s, _, _, _| s.border_1().border_color(rgb(p.focus)))
                        .on_drop(
                            cx.listener(move |this, drag: &DockDrag, _, cx| move_app(&this.model, &drag.id, index, cx)),
                        )
                        .on_click(cx.listener(move |this, _, _, cx| activate_app(&this.model, &click_id, cx)))
                        .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if event.is_middle_click() {
                                launch_app(&this.model, &aux_id, cx);
                            } else if event.is_right_click() {
                                this.hovered = None;
                                toggle_dock_menu(this.model.clone(), aux_id.clone(), offset, cx);
                            }
                        })),
                )
            });

        let shelf_elements: Vec<AnyElement> = if shelf_slots == 0 {
            Vec::new()
        } else {
            let mut items = Vec::with_capacity(shelf_slots + 1);
            items.push(div().flex_none().w(px(SHELF_INSET)).into_any_element());
            for (shelf_index, entry) in visible_shelf.iter().enumerate() {
                let target = Target::Window(entry.address.clone());
                let focus_addr = entry.address.clone();
                let menu_entry = entry.clone();
                let offset = shelf_slot_offset(slot_count, shelf_slots, shelf_index, fit);
                let glyph = render_shelf_glyph(&entry.icon, &apps, &icons, &mark, p.text, fit.icon());
                let indicator = div().h(px(4.)).flex().items_center().justify_center().child(
                    div()
                        .size(px(4.))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(if entry.attention { p.accent } else { p.muted })),
                );
                items.push(
                    div()
                        .id(SharedString::from(format!("dock-shelf-{}", entry.address)))
                        .w(px(fit.slot))
                        .h(px(32.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .gap(px(2.))
                        .rounded(px(7.))
                        .cursor_pointer()
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(
                            div()
                                .size(px(fit.icon()))
                                .flex()
                                .items_center()
                                .justify_center()
                                .opacity(0.65)
                                .child(glyph),
                        )
                        .child(indicator)
                        .on_hover(cx.listener(move |this, entered: &bool, _, cx| {
                            this.hover(target.clone(), offset, *entered, cx)
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hovered = None;
                            cx.notify();
                            focus_window(&this.model, &focus_addr, cx);
                        }))
                        .on_aux_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                            if event.is_right_click() {
                                this.hovered = None;
                                toggle_shelf_menu(this.model.clone(), menu_entry.clone(), offset, cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            if !overflow_shelf.is_empty() {
                let overflow_count = overflow_shelf.len();
                let overflow_offset = shelf_slot_offset(slot_count, shelf_slots, visible_shelf.len(), fit);
                items.push(
                    div()
                        .id("dock-shelf-overflow")
                        .w(px(fit.slot))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(7.))
                        .bg(rgb(p.surface))
                        .border_1()
                        .border_color(rgb(p.line))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.85))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(rgb(p.text))
                        .child(format!("+{overflow_count}"))
                        .on_hover(cx.listener(move |this, entered: &bool, _, cx| {
                            this.hover(Target::Overflow, overflow_offset, *entered, cx);
                        }))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.hovered = None;
                            toggle_minimized_overflow(this.model.clone(), overflow_offset, cx);
                        }))
                        .into_any_element(),
                );
            }
            items
        };

        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_end()
            .gap(px(5.))
            .pb(px(5.))
            .font_family("Manrope")
            .text_color(rgb(p.text))
            .when_some(tip, |d, (label, offset)| {
                d.child(
                    anchored()
                        .anchor(gpui::Anchor::BottomCenter)
                        .position(point(viewport.width / 2. + px(offset), viewport.height - px(50.)))
                        .snap_to_window_with_margin(px(2.))
                        .child(
                            div()
                                .id("dock-tip")
                                .max_w((viewport.width - px(8.)).min(px(288.)))
                                .px(px(9.))
                                .py(px(3.))
                                .rounded(px(7.))
                                .bg(rgb(p.canvas))
                                .border_1()
                                .border_color(rgb(p.line))
                                .text_size(px(12.))
                                .line_height(px(16.))
                                .truncate()
                                .child(label.replace(['\r', '\n'], " ")),
                        ),
                )
            })
            .child(
                div()
                    .id("dock")
                    .flex()
                    .items_center()
                    .gap(px(fit.gap))
                    .px(px(DOCK_INSET - 1.))
                    .py(px(3.))
                    .rounded(px(11.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(p.line))
                    .child(applications)
                    .children(app_slots)
                    .children(shelf_elements),
            )
    }
}

impl Dock {
    fn hover(&mut self, target: Target, offset: f32, entered: bool, cx: &mut Context<Self>) {
        let hover = Hover { target, offset };
        let next = if entered && self.model.read(cx).active_popover.is_none() {
            Some(hover)
        } else if self.hovered.as_ref() == Some(&hover) {
            None
        } else {
            return;
        };
        if self.hovered != next {
            self.hovered = next;
            cx.notify();
        }
    }
}

/// The menu of one app in the dock, opened with a right click on it.
pub(crate) struct DockMenu {
    model: Entity<Model>,
    focus: FocusHandle,
    id: String,
    /// How far the app's slot is from the centre of the dock.
    offset: f32,
}

const DOCK_MENU_WIDTH: f32 = 184.;
const DOCK_MENU_RUNNING_WIDTH: f32 = 256.;
const DOCK_MENU_WINDOWS_MAX_HEIGHT: f32 = 280.;
const DOCK_OVERFLOW_WIDTH: f32 = 276.;
const DOCK_OVERFLOW_LIST_MAX_HEIGHT: f32 = 320.;

impl Popover for DockMenu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.model.update(cx, |m, _| m.dock_menu_for = None);
        window.remove_window();
        cx.refresh_windows();
    }
}

/// One window of an app listed in its right-click dock menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DockMenuWindow {
    pub(crate) address: String,
    pub(crate) title: String,
    /// Workspace number when the window is not on the current workspace.
    pub(crate) workspace: Option<i32>,
    pub(crate) minimized: bool,
    pub(crate) focused: bool,
}

/// Secondary line for a window row in the right-click dock app menu.
pub(crate) fn dock_menu_window_subtitle(window: &DockMenuWindow) -> Option<String> {
    match (window.workspace, window.minimized) {
        (Some(ws), true) => Some(format!("Workspace {ws} · Minimized")),
        (Some(ws), false) => Some(format!("Workspace {ws}")),
        (None, true) => Some("Minimized".into()),
        (None, false) => None,
    }
}

/// Lists an app's open windows for its right-click dock menu, annotating any
/// non-current workspace and minimized state.
pub(crate) fn dock_menu_windows(
    windows: &[&compositor::Client],
    snapshot: &compositor::Snapshot,
    fallback_name: &str,
) -> Vec<DockMenuWindow> {
    windows
        .iter()
        .map(|client| {
            let trimmed = client.title.trim();
            let title = if trimmed.is_empty() {
                fallback_name.to_string()
            } else {
                trimmed.to_string()
            };
            let current = snapshot.visiting.is_none() && client.workspace.id == snapshot.workspace;
            let workspace = (!current && client.workspace.id > 0).then_some(client.workspace.id);
            let focused =
                !client.minimized && !snapshot.active.address.is_empty() && client.address == snapshot.active.address;
            DockMenuWindow {
                address: client.address.clone(),
                title,
                workspace,
                minimized: client.minimized,
                focused,
            }
        })
        .collect()
}

/// What an app's menu in the dock offers.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockMenuItem {
    NewWindow,
    KeepInDock,
    RemoveFromDock,
    Quit,
}

impl DockMenuItem {
    pub(crate) fn label(self) -> &'static str {
        match self {
            DockMenuItem::NewWindow => "New Window",
            DockMenuItem::KeepInDock => "Keep in Dock",
            DockMenuItem::RemoveFromDock => "Remove from Dock",
            DockMenuItem::Quit => "Quit",
        }
    }
}

/// The items of an app's menu: New Window and Quit while it runs, and
/// Remove from Dock, or Keep in Dock where the dock can keep it.
pub(crate) fn dock_menu_items(running: bool, pinned: bool, can_pin: bool) -> Vec<DockMenuItem> {
    let mut items = Vec::new();
    if running {
        items.push(DockMenuItem::NewWindow);
    }
    if pinned {
        items.push(DockMenuItem::RemoveFromDock);
    } else if can_pin {
        items.push(DockMenuItem::KeepInDock);
    }
    if running {
        items.push(DockMenuItem::Quit);
    }
    items
}

impl Render for DockMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let app_windows = crate::dock::windows_of(&m.dock.pins, &m.apps, &self.id, &m.snapshot);
        let running = !app_windows.is_empty();
        let pinned = m.dock.is_pinned(&self.id);
        let can_pin = m.dock.can_pin(&self.id);
        let name = m
            .apps
            .iter()
            .find(|a| a.id == self.id)
            .map_or_else(|| self.id.clone(), |a| a.name.clone());
        let menu_windows = dock_menu_windows(&app_windows, &m.snapshot, &name);
        let menu_width = if menu_windows.is_empty() {
            DOCK_MENU_WIDTH
        } else {
            DOCK_MENU_RUNNING_WIDTH
        };
        let viewport = window.viewport_size();
        let left = (f32::from(viewport.width) / 2. + self.offset - menu_width / 2.)
            .clamp(8., (f32::from(viewport.width) - menu_width - 8.).max(8.));
        let mut panel = div()
            .id("dock-menu")
            .absolute()
            .left(px(left))
            .bottom(px(DOCK_HEIGHT + 2.))
            .w(px(menu_width))
            .p(px(5.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_color(rgb(p.text))
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .text_ellipsis()
                    .child(name),
            );
        if !menu_windows.is_empty() {
            let list_max_h = (f32::from(viewport.height) - DOCK_HEIGHT - 160.).clamp(96., DOCK_MENU_WINDOWS_MAX_HEIGHT);
            let mut window_list = div()
                .id("dock-menu-windows")
                .max_h(px(list_max_h))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(1.));
            for (index, win) in menu_windows.into_iter().enumerate() {
                let focus_addr = win.address.clone();
                let min_addr = win.address.clone();
                let subtitle = dock_menu_window_subtitle(&win);
                let dot = if win.focused {
                    div().flex_none().size(px(5.)).rounded_full().bg(rgb(p.focus))
                } else if win.minimized {
                    div()
                        .flex_none()
                        .size(px(5.))
                        .rounded_full()
                        .border_1()
                        .border_color(rgb(p.muted))
                } else {
                    div().flex_none().size(px(5.)).rounded_full().bg(rgb(p.muted))
                };
                window_list = window_list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .rounded(px(6.))
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(
                            div()
                                .id(("dock-menu-window", index))
                                .flex_1()
                                .min_w_0()
                                .px(px(8.))
                                .py(px(5.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .cursor_pointer()
                                .child(dot)
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_ellipsis()
                                                .text_color(rgb(if win.minimized { p.muted } else { p.text }))
                                                .child(win.title),
                                        )
                                        .when_some(subtitle, |d, sub| {
                                            d.child(
                                                div()
                                                    .text_size(px(10.5))
                                                    .text_color(rgb(p.muted))
                                                    .text_ellipsis()
                                                    .child(sub),
                                            )
                                        }),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    let model = this.model.clone();
                                    this.close(w, cx);
                                    focus_window(&model, &focus_addr, cx);
                                })),
                        )
                        .when(!win.minimized, |row| {
                            row.child(
                                div()
                                    .id(("dock-menu-minimize", index))
                                    .role(Role::Button)
                                    .aria_label("Minimize")
                                    .flex_none()
                                    .mr(px(4.))
                                    .size(px(22.))
                                    .rounded(px(5.))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(rgb(p.elevated())))
                                    .child(div().w(px(9.)).h(px(1.5)).rounded_full().bg(rgb(p.muted)))
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                        let model = this.model.clone();
                                        this.close(w, cx);
                                        minimize_window(&model, &min_addr, cx);
                                    })),
                            )
                        }),
                );
            }
            panel = panel
                .child(window_list)
                .child(div().my(px(3.)).mx(px(4.)).h(px(1.)).bg(rgb(p.line)));
        }
        panel = panel.children(dock_menu_items(running, pinned, can_pin).into_iter().map(|item| {
            let id = self.id.clone();
            div()
                .id(item.label())
                .px(px(8.))
                .py(px(5.))
                .rounded(px(6.))
                .cursor_pointer()
                .hover(move |s| s.bg(rgb(p.surface)))
                .child(item.label())
                .on_click(cx.listener(move |this, _, w, cx| {
                    log::info!("SHELL dock menu {item:?} app={id}");
                    let model = this.model.clone();
                    this.close(w, cx);
                    match item {
                        DockMenuItem::NewWindow => launch_app(&model, &id, cx),
                        DockMenuItem::KeepInDock => pin_app(&model, &id, cx),
                        DockMenuItem::RemoveFromDock => unpin_app(&model, &id, cx),
                        DockMenuItem::Quit => quit_app(&model, &id, cx),
                    }
                }))
        }));
        div()
            .id("dock-menu-backdrop")
            .key_context("DockMenu")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font_family("Manrope")
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}

/// Opens the menu of an app in the dock above its slot, `offset` from the
/// dock's centre, or closes the one that is open.
pub(crate) fn toggle_dock_menu(model: Entity<Model>, id: String, offset: f32, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if open.is_some_and(ActivePopover::is::<DockMenu>) {
        return;
    }
    let model2 = model.clone();
    let shown = id.clone();
    let result = cx.open_window(
        layer(
            "dock-menu",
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
            cx.new(|_| DockMenu {
                model: model2,
                focus,
                id,
                offset,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
                m.dock_menu_for = Some(shown);
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the dock's menu: {e}"),
    }
}

/// Right-click menu for one minimized window icon on the dock shelf.
pub(crate) struct DockShelfMenu {
    model: Entity<Model>,
    focus: FocusHandle,
    entry: crate::dock::ShelfEntry,
    offset: f32,
}

impl Popover for DockShelfMenu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl Render for DockShelfMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let p = self.model.read(cx).palette();
        let viewport = window.viewport_size();
        let menu_width = DOCK_MENU_WIDTH;
        let left = (f32::from(viewport.width) / 2. + self.offset - menu_width / 2.)
            .clamp(8., (f32::from(viewport.width) - menu_width - 8.).max(8.));
        let focus_addr = self.entry.address.clone();
        let close_addr = self.entry.address.clone();
        let panel = div()
            .id("dock-shelf-menu")
            .absolute()
            .left(px(left))
            .bottom(px(DOCK_HEIGHT + 2.))
            .w(px(menu_width))
            .p(px(5.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_color(rgb(p.text))
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(1.))
                    .child(
                        div()
                            .text_size(px(11.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(self.entry.title.clone()),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .text_color(rgb(p.muted))
                            .text_ellipsis()
                            .child(self.entry.place.clone()),
                    ),
            )
            .child(
                div()
                    .id("dock-shelf-restore")
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child("Restore")
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let model = this.model.clone();
                        this.close(w, cx);
                        focus_window(&model, &focus_addr, cx);
                    })),
            )
            .child(
                div()
                    .id("dock-shelf-close")
                    .px(px(8.))
                    .py(px(5.))
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child("Close")
                    .on_click(cx.listener(move |this, _, w, cx| {
                        let model = this.model.clone();
                        this.close(w, cx);
                        close_window(&model, &close_addr, put_agent_surface_away, cx);
                    })),
            );
        div()
            .id("dock-shelf-menu-backdrop")
            .key_context("DockMenu")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font_family("Manrope")
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}

/// Opens the right-click menu for a minimized shelf window above its slot.
pub(crate) fn toggle_shelf_menu(model: Entity<Model>, entry: crate::dock::ShelfEntry, offset: f32, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if open.is_some_and(ActivePopover::is::<DockShelfMenu>) {
        return;
    }
    let model2 = model.clone();
    let result = cx.open_window(
        layer(
            "dock-shelf-menu",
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
            cx.new(|_| DockShelfMenu {
                model: model2,
                focus,
                entry,
                offset,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(w)));
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the minimized window menu: {e}"),
    }
}

/// Popover opened from the dock's `+N` pill listing the remaining minimized
/// windows beyond the five icons shown directly on the shelf.
pub(crate) struct MinimizedOverflowPopover {
    model: Entity<Model>,
    focus: FocusHandle,
    offset: f32,
}

impl Popover for MinimizedOverflowPopover {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl Render for MinimizedOverflowPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let m = self.model.read(cx);
        let p = m.palette();
        let apps = m.apps.clone();
        let icons = m.icons.clone();
        let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(&m.preferences).into()));
        let entries = crate::dock::minimized_shelf_entries(&m.dock.pins, &apps, &m.dock.minimized_order, &m.snapshot);
        let (_, overflow) = crate::dock::shelf_split(&entries);
        let remaining_count = overflow.len();
        let viewport = window.viewport_size();
        let left = (f32::from(viewport.width) / 2. + self.offset - DOCK_OVERFLOW_WIDTH / 2.)
            .clamp(8., (f32::from(viewport.width) - DOCK_OVERFLOW_WIDTH - 8.).max(8.));
        let mut panel = div()
            .id("dock-minimized-overflow")
            .absolute()
            .left(px(left))
            .bottom(px(DOCK_HEIGHT + 2.))
            .w(px(DOCK_OVERFLOW_WIDTH))
            .p(px(5.))
            .flex()
            .flex_col()
            .gap(px(1.))
            .rounded(px(10.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .text_color(rgb(p.text))
            .text_size(px(12.5))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px(px(8.))
                    .pt(px(3.))
                    .pb(px(4.))
                    .text_size(px(11.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(rgb(p.muted))
                    .child(if remaining_count == 1 {
                        "1 more minimized".to_string()
                    } else {
                        format!("{remaining_count} more minimized")
                    }),
            );
        if overflow.is_empty() {
            panel = panel.child(
                div()
                    .px(px(8.))
                    .py(px(6.))
                    .text_size(px(12.))
                    .text_color(rgb(p.muted))
                    .child("No other minimized windows"),
            );
        } else {
            let list_max_h = (f32::from(viewport.height) - DOCK_HEIGHT - 64.).clamp(96., DOCK_OVERFLOW_LIST_MAX_HEIGHT);
            let mut list = div()
                .id("dock-minimized-overflow-list")
                .max_h(px(list_max_h))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap(px(1.));
            for (index, entry) in overflow.iter().enumerate() {
                let focus_addr = entry.address.clone();
                let close_addr = entry.address.clone();
                let glyph = render_shelf_glyph(&entry.icon, &apps, &icons, &mark, p.text, 16.);
                let close_popover_on_close = remaining_count <= 1;
                list = list.child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .rounded(px(6.))
                        .hover(move |s| s.bg(rgb(p.surface)))
                        .child(
                            div()
                                .id(("dock-overflow-window", index))
                                .flex_1()
                                .min_w_0()
                                .px(px(8.))
                                .py(px(5.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .cursor_pointer()
                                .child(
                                    div()
                                        .flex_none()
                                        .size(px(16.))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .opacity(0.75)
                                        .child(glyph),
                                )
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .gap(px(1.))
                                        .child(
                                            div()
                                                .text_size(px(12.))
                                                .text_ellipsis()
                                                .text_color(rgb(p.text))
                                                .child(entry.title.clone()),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .text_color(rgb(p.muted))
                                                .text_ellipsis()
                                                .child(entry.place.clone()),
                                        ),
                                )
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    let model = this.model.clone();
                                    this.close(w, cx);
                                    focus_window(&model, &focus_addr, cx);
                                })),
                        )
                        .child(
                            div()
                                .id(("dock-overflow-close", index))
                                .role(Role::Button)
                                .aria_label("Close")
                                .flex_none()
                                .mr(px(4.))
                                .size(px(22.))
                                .rounded(px(5.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .hover(move |s| s.bg(rgb(p.elevated())))
                                .child(icon("close", p.muted, 11.))
                                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                                .on_click(cx.listener(move |this, _, w, cx| {
                                    let model = this.model.clone();
                                    if close_popover_on_close {
                                        this.close(w, cx);
                                    }
                                    close_window(&model, &close_addr, put_agent_surface_away, cx);
                                })),
                        ),
                );
            }
            panel = panel.child(list);
        }
        div()
            .id("dock-minimized-overflow-backdrop")
            .key_context("DockMenu")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font_family("Manrope")
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
    }
}

/// Opens the `+N` overflow popover of remaining minimized windows above the
/// pill, or closes it if already open.
pub(crate) fn toggle_minimized_overflow(model: Entity<Model>, offset: f32, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if open.is_some_and(ActivePopover::is::<MinimizedOverflowPopover>) {
        return;
    }
    let model2 = model.clone();
    let result = cx.open_window(
        layer(
            "dock-minimized",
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
            cx.new(|_| MinimizedOverflowPopover {
                model: model2,
                focus,
                offset,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(w)));
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the minimized overflow popover: {e}"),
    }
}
