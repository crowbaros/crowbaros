// SPDX-License-Identifier: MIT
use gpui::layer_shell::{Anchor, KeyboardInteractivity, Layer};
use gpui::{prelude::*, *};

use crate::{
    compositor,
    icons::app_icon,
    launcher, theme,
    ui::{
        ActivePopover, Close, DOCK_HEIGHT, DOCK_LAYER_HEIGHT, DOCK_WIDTH, Model, clear_active_popover_if,
        close_active_popover, icon, layer,
    },
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DockPinState {
    Idle,
    Running { attention: bool },
    Focused { attention: bool },
}

/// How an app in the dock shows: idle, running, or with the keyboard in one
/// of its windows, and whether one of them wants attention.
pub(crate) fn dock_pin_state(windows: &[&compositor::Client], active: &compositor::Client) -> DockPinState {
    if windows.is_empty() {
        return DockPinState::Idle;
    }
    let attention = windows.iter().any(|c| c.attention);
    if !active.address.is_empty() && windows.iter().any(|c| c.address == active.address) {
        DockPinState::Focused { attention }
    } else {
        DockPinState::Running { attention }
    }
}

pub(crate) struct Dock {
    pub(crate) model: Entity<Model>,
    /// The name of the app under the pointer, shown above the dock.
    pub(crate) hovered: Option<SharedString>,
    /// The width the dock's layer was last asked to take.
    pub(crate) width: f32,
    /// Whether the dock has drawn a frame, so the compositor has configured
    /// its layer. A layer resized before then is placed at its first size.
    pub(crate) drawn: bool,
}

/// How long an app started from the dock pulses while no window comes.
pub(crate) const LAUNCH_PULSE: std::time::Duration = std::time::Duration::from_secs(12);
/// Each slot's width and the gap between slots.
const SLOT_WIDTH: f32 = 36.;
const SLOT_GAP: f32 = 4.;
/// The dock's padding and border, each side, around its slots.
const DOCK_INSET: f32 = 6.;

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

/// The slots' size for `slots` apps besides Applications on a display of
/// `display_width`, or full size where its width is not known.
pub(crate) fn dock_fit(slots: usize, display_width: Option<f32>) -> DockFit {
    let full = DockFit {
        slot: SLOT_WIDTH,
        gap: SLOT_GAP,
    };
    let Some(display) = display_width else {
        return full;
    };
    let n = (slots + 1) as f32;
    let room = display - 2. * (DOCK_MARGIN + DOCK_INSET);
    let needed = n * SLOT_WIDTH + (n - 1.) * SLOT_GAP;
    if needed <= room {
        return full;
    }
    let scale = (room / needed).clamp(MIN_SLOT_WIDTH / SLOT_WIDTH, 1.);
    DockFit {
        slot: (SLOT_WIDTH * scale).floor(),
        gap: (SLOT_GAP * scale).floor(),
    }
}

/// How wide the dock's pill is with `slots` apps besides Applications.
pub(crate) fn dock_pill_width(slots: usize, fit: DockFit) -> f32 {
    let n = (slots + 1) as f32;
    n * fit.slot + (n - 1.) * fit.gap + 2. * DOCK_INSET
}

/// How wide the dock's layer is, with room either side for the name of the
/// app under the pointer, and no wider than its display.
pub(crate) fn dock_layer_width(slots: usize, display_width: Option<f32>) -> f32 {
    let width = (dock_pill_width(slots, dock_fit(slots, display_width)) + 120.).max(DOCK_WIDTH);
    display_width.map_or(width, |display| width.min(display))
}

/// How far the centre of slot `index` (Applications is 0) is from the
/// centre of the dock.
pub(crate) fn slot_offset(slots: usize, index: usize, fit: DockFit) -> f32 {
    DOCK_INSET + index as f32 * (fit.slot + fit.gap) + fit.slot / 2. - dock_pill_width(slots, fit) / 2.
}

/// Brings the dock up to date with the apps installed and the windows open,
/// and ends the pulse of each app whose window came.
pub(crate) fn reconcile_dock(m: &mut Model) -> bool {
    let changed = m.dock.reconcile(&m.apps, &m.snapshot.clients);
    let (pins, apps, snapshot) = (&m.dock.pins, &m.apps, &m.snapshot);
    let before = m.dock_launching.len();
    m.dock_launching.retain(|id, (at, count)| {
        at.elapsed() < LAUNCH_PULSE && crate::dock::windows_of(pins, apps, id, snapshot).len() <= *count
    });
    changed || before != m.dock_launching.len()
}

fn change_dock(model: &Entity<Model>, cx: &mut App, change: impl FnOnce(&mut crate::dock::Dock) -> bool) {
    let changed = model.update(cx, |m, _| {
        if !change(&mut m.dock) {
            return false;
        }
        reconcile_dock(m);
        m.dock_keeper.keep(&m.dock.pins);
        log::info!("SHELL dock pins={}", m.dock.pins.join(","));
        true
    });
    if changed {
        cx.refresh_windows();
    }
}

/// Keeps an app in the dock, after its last pin.
pub(crate) fn pin_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    change_dock(model, cx, |dock| dock.pin(id));
}

/// No longer keeps an app in the dock.
pub(crate) fn unpin_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    change_dock(model, cx, |dock| dock.unpin(id));
}

/// Moves an app to another slot and pins it there.
pub(crate) fn move_app(model: &Entity<Model>, id: &str, to: usize, cx: &mut App) {
    change_dock(model, cx, |dock| dock.move_to(id, to));
}

/// Starts a new window of an app, and has it pulse in the dock until the
/// window comes.
pub(crate) fn launch_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    model.update(cx, |m, _| {
        let Some(app) = m.apps.iter().find(|a| a.id == id) else {
            return;
        };
        let count = crate::dock::windows_of(&m.dock.pins, &m.apps, id, &m.snapshot).len();
        log::info!("SHELL dock launch app={id}");
        m.launcher_client
            .launch(app.path.clone(), m.compositor.clone(), m.tx.carrying());
        m.dock_launching
            .insert(id.to_string(), (std::time::Instant::now(), count));
    });
    cx.refresh_windows();
}

/// A click on an app: brings one of its windows forward, the next one each
/// click, or starts it when it has none.
pub(crate) fn activate_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    let m = model.read(cx);
    match crate::dock::window_to_focus(&m.dock.pins, &m.apps, id, &m.snapshot) {
        Some(address) => m.compositor.focus_window(address),
        None => launch_app(model, id, cx),
    }
}

/// Asks each of an app's windows to close.
pub(crate) fn quit_app(model: &Entity<Model>, id: &str, cx: &mut App) {
    let m = model.read(cx);
    let windows: Vec<String> = crate::dock::windows_of(&m.dock.pins, &m.apps, id, &m.snapshot)
        .into_iter()
        .map(|client| client.address.clone())
        .collect();
    log::info!("SHELL dock quit app={id} windows={}", windows.len());
    m.compositor.close_windows(windows);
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
        let p = m.palette();
        let apps = m.apps.clone();
        let icons = m.icons.clone();
        let snapshot = m.snapshot.clone();
        let pins = m.dock.pins.clone();
        let slots = m.dock.slots.clone();
        let launching = m.dock_launching.clone();
        let menu_for = m.dock_menu_for.clone();
        let hovered = self.hovered.clone();

        let display_width = window
            .display(cx)
            .map(|display| f32::from(display.bounds().size.width))
            .filter(|width| *width >= 1.);
        let fit = dock_fit(slots.len(), display_width);
        let width = dock_layer_width(slots.len(), display_width);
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

        let slot_count = slots.len();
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
                if hovered.as_deref() == Some("Applications") {
                    p.text
                } else {
                    p.muted
                },
                20.,
            ))
            .child(div().h(px(4.)))
            .on_hover(cx.listener(|this, entered: &bool, _, cx| this.hover("Applications".into(), *entered, cx)))
            .drag_over::<DockDrag>(move |s, _, _, _| s.bg(rgb(p.surface)))
            .on_drop(cx.listener(|this, drag: &DockDrag, _, cx| move_app(&this.model, &drag.id, 0, cx)))
            .on_click(cx.listener(|this, _, _, cx| launcher::toggle(this.model.clone(), cx)));

        let app_slots = slots.into_iter().enumerate().filter_map(|(index, id)| {
            let app = apps.iter().find(|a| a.id == id)?.clone();
            let windows = crate::dock::windows_of(&pins, &apps, &id, &snapshot);
            let state = dock_pin_state(&windows, &snapshot.active);
            let pulsing = launching
                .get(&id)
                .is_some_and(|(at, count)| windows.len() <= *count && at.elapsed() < LAUNCH_PULSE);
            let is_focused = matches!(state, DockPinState::Focused { .. });
            let label: SharedString = app.name.clone().into();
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
                    DockPinState::Idle => slot,
                });
            let glyph = div()
                .size(px(fit.icon()))
                .flex()
                .items_center()
                .justify_center()
                .child(app_icon(&app, &icons, p.text, fit.icon()));
            let glyph = if pulsing {
                glyph
                    .with_animation(
                        SharedString::from(format!("dock-pulse-{id}")),
                        Animation::new(std::time::Duration::from_millis(1200))
                            .repeat()
                            .with_easing(pulsating_between(0.3, 1.)),
                        gpui::Styled::opacity,
                    )
                    .into_any_element()
            } else {
                glyph.into_any_element()
            };
            let drag = DockDrag {
                id: id.clone(),
                icon: app.clone(),
                icons: icons.clone(),
                palette: p,
            };
            let (click_id, aux_id) = (id.clone(), id.clone());
            let hover_label = label.clone();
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
                    .on_hover(
                        cx.listener(move |this, entered: &bool, _, cx| this.hover(hover_label.clone(), *entered, cx)),
                    )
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
                            toggle_dock_menu(
                                this.model.clone(),
                                aux_id.clone(),
                                slot_offset(slot_count, index + 1, fit),
                                cx,
                            );
                        }
                    })),
            )
        });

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
            .when_some(hovered.filter(|_| menu_for.is_none()), |d, label| {
                d.child(
                    div()
                        .max_w(px(self.width - 16.))
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(6.))
                        .bg(rgb(p.canvas))
                        .border_1()
                        .border_color(rgb(p.line))
                        .text_size(px(11.))
                        .text_color(rgb(p.text))
                        .text_ellipsis()
                        .child(label),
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
                    .children(app_slots),
            )
    }
}

impl Dock {
    fn hover(&mut self, label: SharedString, entered: bool, cx: &mut Context<Self>) {
        let next = if entered {
            Some(label)
        } else if self.hovered.as_ref() == Some(&label) {
            None
        } else {
            self.hovered.clone()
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

impl DockMenu {
    pub(crate) fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, |p| matches!(p, ActivePopover::DockMenu(_)), cx);
        self.model.update(cx, |m, _| m.dock_menu_for = None);
        window.remove_window();
        cx.refresh_windows();
    }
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
        let running = !crate::dock::windows_of(&m.dock.pins, &m.apps, &self.id, &m.snapshot).is_empty();
        let pinned = m.dock.is_pinned(&self.id);
        let can_pin = m.dock.can_pin(&self.id);
        let name = m
            .apps
            .iter()
            .find(|a| a.id == self.id)
            .map_or_else(|| self.id.clone(), |a| a.name.clone());
        let viewport = window.viewport_size();
        let left = (f32::from(viewport.width) / 2. + self.offset - DOCK_MENU_WIDTH / 2.)
            .clamp(8., (f32::from(viewport.width) - DOCK_MENU_WIDTH - 8.).max(8.));
        let panel = div()
            .id("dock-menu")
            .absolute()
            .left(px(left))
            .bottom(px(DOCK_HEIGHT + 2.))
            .w(px(DOCK_MENU_WIDTH))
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
            )
            .children(dock_menu_items(running, pinned, can_pin).into_iter().map(|item| {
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
    if matches!(open, Some(ActivePopover::DockMenu(_))) {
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
                m.active_popover = Some(ActivePopover::DockMenu(w));
                m.dock_menu_for = Some(shown);
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the dock's menu: {e}"),
    }
}
