// SPDX-License-Identifier: MIT
mod menu;
mod paging;
#[cfg(test)]
mod tests;

use menu::toggle_shelf_menu;
pub(crate) use menu::{toggle_dock_menu, toggle_minimized_overflow};

use gpui::{prelude::*, *};

use crate::{
    compositor,
    dock::Target,
    drawer::bar_mark_asset,
    icons::app_icon,
    launcher,
    model::{LAUNCH_PULSE, Model, activate_app, focus_window, launch_app, move_app},
    theme,
    ui::{DOCK_LAYER_HEIGHT, DOCK_WIDTH, icon, layer_display_size},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockPinState {
    Idle,
    Minimized { attention: bool },
    Running { attention: bool },
    Focused { attention: bool },
}

impl DockPinState {
    fn description(self) -> Option<&'static str> {
        match self {
            Self::Idle => None,
            Self::Minimized { attention: false } => Some("Minimized"),
            Self::Minimized { attention: true } => Some("Minimized · Needs attention"),
            Self::Running { attention: false } => Some("Running"),
            Self::Running { attention: true } => Some("Running · Needs attention"),
            Self::Focused { attention: false } => Some("Current app"),
            Self::Focused { attention: true } => Some("Current app · Needs attention"),
        }
    }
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

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Hover {
    target: Target,
    offset: f32,
}

struct Label {
    offset: f32,
    title: String,
    place: Option<String>,
}

impl Target {
    fn item(&self, model: &Model, shelf: &[crate::dock::ShelfEntry]) -> Option<usize> {
        match self {
            Self::App(id) => model.dock.slots.iter().position(|slot| slot == id),
            Self::Window(address) => crate::dock::shelf_split(shelf)
                .0
                .iter()
                .position(|entry| &entry.address == address)
                .map(|index| model.dock.slots.len() + index),
            Self::Applications | Self::Overflow => None,
        }
    }

    fn label(&self, model: &Model, shelf: &[crate::dock::ShelfEntry], fit: DockFit) -> Option<Label> {
        if fit.paged()
            && self
                .item(model, shelf)
                .is_some_and(|index| !fit.range().contains(&index))
        {
            return None;
        }
        let slots = &model.dock.slots;
        let count = crate::dock::shelf_slot_count(shelf.len());
        let app_offset = |index| slot_offset_with_shelf(slots.len(), count, index, fit);
        let shelf_offset = |index| shelf_slot_offset(slots.len(), count, index, fit);
        let (visible, overflow) = crate::dock::shelf_split(shelf);
        let (offset, title, place) = match self {
            Self::Applications => (app_offset(0), "Applications".into(), None),
            Self::App(id) => {
                let index = slots.iter().position(|slot| slot == id)?;
                let app = model.apps.iter().find(|app| &app.id == id)?;
                (app_offset(index + 1), app.name.clone(), None)
            }
            Self::Window(address) => {
                let index = visible.iter().position(|entry| &entry.address == address)?;
                let entry = &visible[index];
                (shelf_offset(index), entry.title.clone(), Some(entry.place()))
            }
            Self::Overflow if !overflow.is_empty() => (
                shelf_offset(visible.len()),
                format!("{} more minimized", overflow.len()),
                None,
            ),
            Self::Overflow => return None,
        };
        Some(Label { offset, title, place })
    }
}

impl Hover {
    fn label(&self, model: &Model, shelf: &[crate::dock::ShelfEntry], fit: DockFit) -> Option<Label> {
        let label = self.target.label(model, shelf, fit)?;
        ((label.offset - self.offset).abs() < 0.5).then_some(label)
    }
}

pub(crate) struct Dock {
    model: Entity<Model>,
    pub(crate) hovered: Option<Hover>,
    paging: paging::Paging,
    /// The width the dock's layer was last asked to take.
    width: f32,
    /// Whether the dock has drawn a frame, so the compositor has configured
    /// its layer. A layer resized before then is placed at its first size.
    drawn: bool,
    /// The redraw that steps the pulses of apps started from the dock.
    pulse_redraw: Option<Task<()>>,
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
    count_extra: f32,
    first: usize,
    visible: usize,
    last: usize,
}

impl DockFit {
    /// How big an app's icon is in a slot of this size.
    pub(crate) fn icon(self) -> f32 {
        if self.paged() {
            14.
        } else {
            (20. * self.slot / SLOT_WIDTH).round()
        }
    }

    fn range(self) -> std::ops::Range<usize> {
        self.first..self.first + self.visible
    }

    fn paged(self) -> bool {
        self.last > 0
    }

    fn for_model(
        model: &Model,
        shelf: &[crate::dock::ShelfEntry],
        display_width: Option<f32>,
        reveal: Option<&Target>,
    ) -> Self {
        let apps = &model.dock.slots;
        let mut fit = dock_fit_with_shelf(apps.len(), shelf.len(), display_width);
        fit.first = model.dock_first.min(fit.last);
        if let Some(target) = reveal
            && let Some(index) = target.item(model, shelf)
        {
            fit.first = fit.first.min(index).max((index + 1).saturating_sub(fit.visible));
        }
        fit
    }
}

/// The slots' size for `slots` apps besides Applications and `shelf_slots`
/// minimized shelf slots on a display of `display_width`, or full size where
/// its width is not known.
pub(crate) fn dock_fit_with_shelf(slots: usize, minimized: usize, display_width: Option<f32>) -> DockFit {
    let shelf_slots = crate::dock::shelf_slot_count(minimized);
    let count_width = minimized
        .saturating_sub(crate::dock::MAX_SHELF_ICONS)
        .checked_ilog10()
        .map_or(0., |digits| MIN_SLOT_WIDTH + 8. * digits as f32);
    let room = display_width.unwrap_or(f32::INFINITY) - 2. * (DOCK_MARGIN + DOCK_INSET);
    let overflow = usize::from(shelf_slots > crate::dock::MAX_SHELF_ICONS);
    let items = slots + shelf_slots - overflow;
    let mut fit = DockFit {
        slot: SLOT_WIDTH,
        gap: SLOT_GAP,
        count_extra: (count_width - SLOT_WIDTH).max(0.),
        first: 0,
        visible: items,
        last: 0,
    };
    let total = (1 + slots + shelf_slots) as f32;
    let shelf = shelf_slots > 0;
    let inset = if shelf { SHELF_INSET } else { 0. };
    let gaps = if shelf { total } else { total - 1. };
    let full = total * SLOT_WIDTH + gaps * SLOT_GAP;
    if full + inset + fit.count_extra <= room {
        return fit;
    }
    let mut scale = (room - inset) / full;
    if overflow > 0 {
        scale = scale.min((room - inset - count_width) / (full - SLOT_WIDTH));
    }
    let scale = scale.clamp(MIN_SLOT_WIDTH / SLOT_WIDTH, 1.);
    fit.slot = (SLOT_WIDTH * scale).floor();
    fit.gap = (SLOT_GAP * scale).floor();
    fit.count_extra = (count_width - fit.slot).max(0.);
    if total * fit.slot + gaps * fit.gap + inset + fit.count_extra > room {
        let available = if shelf {
            room - inset - fit.count_extra
        } else {
            room + fit.gap
        };
        let count = (available / (fit.slot + fit.gap)).floor() as usize;
        fit.visible = count.saturating_sub(3 + overflow).max(1).min(items);
        fit.last = items - fit.visible;
    }
    fit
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
    let total_slots = if fit.paged() {
        3 + fit.visible + usize::from(shelf_slots > crate::dock::MAX_SHELF_ICONS)
    } else {
        1 + slots + shelf_slots
    } as f32;
    let (gaps, inset) = if shelf_slots > 0 {
        (total_slots, SHELF_INSET)
    } else {
        (total_slots - 1., 0.)
    };
    total_slots * fit.slot + gaps * fit.gap + inset + fit.count_extra + 2. * DOCK_INSET
}

/// How wide the dock's pill is with `slots` apps besides Applications.
#[cfg(test)]
pub(crate) fn dock_pill_width(slots: usize, fit: DockFit) -> f32 {
    dock_pill_width_with_shelf(slots, 0, fit)
}

/// How wide the dock's layer is with `shelf_slots` minimized shelf slots, with
/// room either side for the name of the item under the pointer, and no wider
/// than its display.
pub(crate) fn dock_layer_width_with_shelf(slots: usize, minimized: usize, display_width: Option<f32>) -> f32 {
    let fit = dock_fit_with_shelf(slots, minimized, display_width);
    let shelf_slots = crate::dock::shelf_slot_count(minimized);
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
    let index = if fit.paged() && index > 0 {
        index + 1 - fit.first
    } else {
        index
    };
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
    let index = if !fit.paged() {
        1 + slots + shelf_index
    } else if shelf_index == crate::dock::MAX_SHELF_ICONS {
        3 + fit.visible
    } else {
        2 + slots + shelf_index - fit.first
    };
    let width = if shelf_index == crate::dock::MAX_SHELF_ICONS {
        fit.slot + fit.count_extra
    } else {
        fit.slot
    };
    DOCK_INSET + index as f32 * (fit.slot + fit.gap) + SHELF_INSET + fit.gap + width / 2.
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

        let display_width = layer_display_size(window, cx)
            .map(|display| f32::from(display.width))
            .filter(|width| *width >= 1.);
        let fit = DockFit::for_model(m, &shelf_entries, display_width, menu_for.as_ref());
        let width = dock_layer_width_with_shelf(slots.len(), shelf_entries.len(), display_width);
        let viewport = window.viewport_size();
        let changed = (width - self.width).abs() > 0.5;
        let tip = self.hovered.as_ref().and_then(|hover| {
            if m.active_popover.is_some() || cx.has_active_drag() || changed {
                return None;
            }
            hover.label(m, &shelf_entries, fit)
        });
        if changed || self.paging.pressed.is_some_and(|at| at != fit) {
            self.paging.pressed = None;
        }
        if m.dock_first != fit.first {
            self.model.update(cx, |m, _| m.dock_first = fit.first);
        }
        if tip.is_none() {
            self.hovered = None;
        }
        if !self.drawn {
            let dock = cx.entity();
            window.on_next_frame(move |_, cx| {
                dock.update(cx, |dock, cx| {
                    dock.drawn = true;
                    cx.notify();
                });
            });
        } else if changed || (width - f32::from(window.bounds().size.width)).abs() >= 1. {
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
            .role(Role::Button)
            .aria_label("Applications")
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
            .on_click(self.click(cx, |this, _, cx| launcher::toggle(this.model.clone(), cx)));

        let shown = slots.into_iter().enumerate().skip(fit.first).take(fit.visible);
        let app_slots = shown.filter_map(|(index, id)| {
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
                    .role(Role::Button)
                    .aria_label(app.name.clone())
                    .when_some(state.description(), StatefulInteractiveElement::aria_description)
                    .w(px(fit.slot))
                    .h(px(32.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap(px(2.))
                    .rounded(px(7.))
                    .cursor_pointer()
                    .when(is_focused || menu_for.as_ref() == Some(&target), |d| {
                        d.bg(rgb(p.surface))
                    })
                    .hover(move |s| s.bg(rgb(p.surface)))
                    .child(glyph)
                    .child(indicator)
                    .on_hover(cx.listener(move |this, entered: &bool, _, cx| {
                        this.hover(target.clone(), offset, *entered, cx);
                    }))
                    .on_drag(drag, |drag, _, _, cx| cx.new(|_| drag.clone()))
                    .drag_over::<DockDrag>(move |s, _, _, _| s.border_1().border_color(rgb(p.focus)))
                    .on_drop(
                        cx.listener(move |this, drag: &DockDrag, _, cx| move_app(&this.model, &drag.id, index, cx)),
                    )
                    .on_click(self.click(cx, move |this, _, cx| activate_app(&this.model, &click_id, cx)))
                    .on_aux_click(self.click(cx, move |this, event, cx| {
                        if event.is_middle_click() {
                            launch_app(&this.model, &aux_id, cx);
                        } else if event.is_right_click() {
                            this.hovered = None;
                            toggle_dock_menu(this.model.clone(), aux_id.clone(), cx);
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
                if !fit.range().contains(&(slot_count + shelf_index)) {
                    continue;
                }
                let target = Target::Window(entry.address.clone());
                let focus_addr = entry.address.clone();
                let menu_address = entry.address.clone();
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
                        .role(Role::Button)
                        .aria_label(format!("Restore {} · {}", entry.title, entry.place()))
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
                            this.hover(target.clone(), offset, *entered, cx);
                        }))
                        .on_click(self.click(cx, move |this, _, cx| {
                            this.hovered = None;
                            cx.notify();
                            focus_window(&this.model, &focus_addr, cx);
                        }))
                        .on_aux_click(self.click(cx, move |this, event, cx| {
                            if event.is_right_click() {
                                this.hovered = None;
                                toggle_shelf_menu(this.model.clone(), menu_address.clone(), cx);
                            }
                        }))
                        .into_any_element(),
                );
            }
            if fit.paged() {
                items.push(self.arrow(true, fit, p, cx).into_any_element());
            }
            if !overflow_shelf.is_empty() {
                let overflow_count = overflow_shelf.len();
                let overflow_offset = shelf_slot_offset(slot_count, shelf_slots, visible_shelf.len(), fit);
                items.push(
                    div()
                        .id("dock-shelf-overflow")
                        .role(Role::Button)
                        .aria_label(format!("{overflow_count} more minimized"))
                        .w(px(fit.slot + fit.count_extra))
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
                        .on_click(self.click(cx, move |this, _, cx| {
                            this.hovered = None;
                            toggle_minimized_overflow(this.model.clone(), cx);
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
            .when_some(tip, |d, label| {
                d.child(
                    anchored()
                        .anchor(gpui::Anchor::BottomCenter)
                        .position(point(viewport.width / 2. + px(label.offset), viewport.height - px(50.)))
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
                                .flex()
                                .items_center()
                                .gap(px(6.))
                                .child(div().min_w_0().truncate().child(label.title.replace(['\r', '\n'], " ")))
                                .when_some(label.place, |d, place| {
                                    d.child(div().flex_none().text_color(rgb(p.muted)).child(format!("·  {place}")))
                                }),
                        ),
                )
            })
            .child(
                div()
                    .id("dock")
                    .capture_any_mouse_down(cx.listener(move |this, _, _, cx| {
                        this.paging.pressed = (this.model.read(cx).dock_first == fit.first).then_some(fit);
                    }))
                    .when(fit.paged(), |d| {
                        d.on_scroll(cx.listener(move |this, event, _, cx| {
                            this.scroll(event, fit, cx);
                        }))
                    })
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
                    .when(fit.paged(), |d| d.child(self.arrow(false, fit, p, cx)))
                    .children(app_slots)
                    .when(fit.paged() && shelf_slots == 0, |d| {
                        d.child(self.arrow(true, fit, p, cx))
                    })
                    .children(shelf_elements),
            )
    }
}

impl Dock {
    pub(crate) fn new(model: Entity<Model>, width: f32) -> Self {
        Self {
            model,
            width,
            hovered: None,
            paging: Default::default(),
            drawn: false,
            pulse_redraw: None,
        }
    }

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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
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
