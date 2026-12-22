// SPDX-License-Identifier: MIT
mod header;
mod layout;

use super::{DockMenuItem, Target, dock_menu_items, dock_menu_window_subtitle, dock_menu_windows, render_shelf_glyph};
use crate::{
    dock::{self, ShelfIcon},
    drawer::{bar_mark_asset, put_agent_surface_away},
    model::{
        ActivePopover, Model, Popover, activate_app, clear_active_popover_if, close_active_popover, close_window,
        focus_window, launch_app, minimize_window, pin_app, quit_app, unpin_app,
    },
    theme::Palette,
    ui::{Close, DOCK_HEIGHT, layer},
};
use crowbar_ui::Icon;
use crowbar_ui::{FocusPool, compact::signal, is_activate_key};
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};
use layout::Layout;

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum Command {
    Open,
    App(DockMenuItem),
    Focus(String),
    Minimize(String),
    Close(String),
}

enum Glyph {
    Icon(ShelfIcon, Option<i32>),
    Window {
        icon: Option<ShelfIcon>,
        minimized: bool,
        focused: bool,
        workspace: Option<i32>,
    },
}

struct Row {
    label: String,
    detail: Option<String>,
    agent: bool,
    glyph: Option<Glyph>,
    primary: Command,
    secondary: Option<Command>,
}

impl Row {
    fn action(label: impl Into<String>, command: Command) -> Self {
        Self {
            label: label.into(),
            detail: None,
            agent: false,
            glyph: None,
            primary: command,
            secondary: None,
        }
    }

    fn listed_window(&self) -> bool {
        matches!(self.glyph, Some(Glyph::Window { icon: None, .. }))
    }

    fn aside(&self, compact: bool) -> Option<String> {
        match &self.glyph {
            Some(Glyph::Window {
                icon,
                workspace,
                minimized,
                focused,
            }) => {
                if compact {
                    return match (workspace, *minimized && icon.is_some()) {
                        (Some(ws), true) => Some(format!("W{ws} · Minimized")),
                        (Some(ws), false) => Some(format!("W{ws}")),
                        (None, true) => Some("Minimized".into()),
                        (None, false) => None,
                    };
                }
                if icon.is_some() {
                    return None;
                }
                workspace
                    .map(|ws| format!("Workspace {ws}"))
                    .or_else(|| focused.then(|| "Current".into()))
            }
            Some(Glyph::Icon(_, Some(ws))) if compact => Some(format!("W{ws}")),
            _ => None,
        }
    }

    fn commands(&self) -> impl Iterator<Item = &Command> {
        std::iter::once(&self.primary).chain(self.secondary.as_ref())
    }
}

const ROW_HEIGHT: f32 = 32.;
const DETAIL_HEIGHT: f32 = 46.;
const GAP: f32 = 2.;

enum RowHeading {
    Standard,
    Window,
    Shelf(String),
    SharedWorkspace,
}

struct Menu {
    offset: f32,
    title: Option<String>,
    context: Option<String>,
    agent: bool,
    rows: Vec<Row>,
    width: f32,
}

impl Menu {
    fn for_target(target: &Target, model: &Model, display_width: Option<f32>) -> Option<Self> {
        let entries = dock::minimized_shelf_entries(
            &model.dock.pins,
            &model.apps,
            &model.dock.minimized_order,
            &model.snapshot,
        );
        let fit = super::DockFit::for_model(model, &entries, display_width, Some(target));
        let label = target.label(model, &entries, fit)?;
        match target {
            Target::Applications => return None,
            Target::App(id) => return Self::app(id, model, label.offset),
            Target::Overflow => {}
            Target::Window(address) => {
                return Some(Self {
                    offset: label.offset,
                    title: Some(label.title),
                    context: label.place,
                    agent: label.agent,
                    rows: vec![
                        Row::action("Restore", Command::Focus(address.clone())),
                        Row::action("Close", Command::Close(address.clone())),
                    ],
                    width: 232.,
                });
            }
        }
        let (_, overflow) = dock::shelf_split(&entries);
        Some(Self {
            offset: label.offset,
            title: Some(label.title),
            context: overflow
                .first()
                .filter(|first| overflow.len() > 1 && overflow.iter().all(|entry| entry.workspace == first.workspace))
                .map(dock::ShelfEntry::place),
            agent: false,
            rows: overflow
                .iter()
                .map(|entry| Row {
                    label: entry.title.clone(),
                    detail: Some(entry.place()),
                    agent: entry.agent,
                    glyph: Some(Glyph::Icon(entry.icon.clone(), Some(entry.workspace))),
                    primary: Command::Focus(entry.address.clone()),
                    secondary: Some(Command::Close(entry.address.clone())),
                })
                .collect(),
            width: 280.,
        })
    }

    fn app(id: &str, model: &Model, offset: f32) -> Option<Self> {
        let app = model.apps.iter().find(|app| app.id == id)?;
        let windows = dock::windows_of(&model.dock.pins, &model.apps, id, &model.snapshot);
        let running = !windows.is_empty();
        let pinned = model.dock.is_pinned(id);
        if !running && !pinned {
            return None;
        }
        let mut rows = Vec::new();
        let listed = dock_menu_windows(&windows, &model.snapshot, &app.name);
        let title = listed
            .first()
            .filter(|win| listed.len() > 1 || win.title != app.name)
            .map(|_| app.name.clone());
        if !running {
            let mut open = Row::action(format!("Open {}", app.name), Command::Open);
            open.glyph = Some(Glyph::Icon(ShelfIcon::App(app.id.clone()), None));
            rows.push(open);
        }
        for win in listed {
            let detail = dock_menu_window_subtitle(&win).or_else(|| win.focused.then(|| "Current window".into()));
            rows.push(Row {
                label: win.title,
                detail,
                agent: win.agent,
                glyph: Some(Glyph::Window {
                    icon: (windows.len() == 1).then(|| ShelfIcon::App(app.id.clone())),
                    minimized: win.minimized,
                    focused: win.focused,
                    workspace: win.workspace,
                }),
                secondary: (!win.minimized).then(|| Command::Minimize(win.address.clone())),
                primary: Command::Focus(win.address),
            });
        }
        rows.extend(
            dock_menu_items(running, pinned, model.dock.can_pin(id))
                .into_iter()
                .map(|item| Row::action(item.label(), Command::App(item))),
        );
        Some(Self {
            offset,
            title,
            context: None,
            agent: false,
            rows,
            width: match windows.len() {
                0 => 204.,
                1 => 256.,
                _ => 280.,
            },
        })
    }

    fn commands(&self) -> impl Iterator<Item = &Command> {
        self.rows.iter().flat_map(Row::commands)
    }

    fn actions_start(&self) -> usize {
        self.rows
            .iter()
            .position(|row| matches!(row.primary, Command::App(_)))
            .unwrap_or(self.rows.len())
    }

    fn row_height(&self, split: usize) -> f32 {
        let rows = &self.rows[..split];
        if self.context.is_none() && !rows[0].listed_window() && rows.iter().any(|row| row.detail.is_some()) {
            DETAIL_HEIGHT
        } else {
            ROW_HEIGHT
        }
    }

    fn describe_range(&mut self, first: usize, visible: usize, total: usize) {
        let minimized = self.rows[..total]
            .iter()
            .filter(|row| {
                matches!(
                    row.glyph,
                    Some(Glyph::Window {
                        icon: None,
                        minimized: true,
                        ..
                    })
                )
            })
            .count();
        let range = (visible < total).then(|| format!("{}–{} of {total}", first + 1, first + visible));
        if minimized == total {
            self.context = Some(format!("{} minimized", range.unwrap_or_else(|| total.to_string())));
            return;
        }
        if minimized > 0 {
            self.context = Some(format!("{minimized} minimized"));
        }
        if let Some(range) = range {
            self.context = Some(match self.context.take() {
                Some(context) => format!("{range} · {context}"),
                None => range,
            });
        }
    }

    fn row_index(&self, command: &Command) -> Option<usize> {
        self.rows
            .iter()
            .position(|row| row.commands().any(|item| item == command))
    }

    fn step(&self, current: Option<&Command>, key: &str, shift: bool) -> Option<&Command> {
        let count = self.rows.len();
        let index = current.and_then(|command| self.row_index(command));
        match key {
            "home" => Some(&self.rows.first()?.primary),
            "end" => Some(&self.rows.last()?.primary),
            "down" => Some(&self.rows[index.map_or(0, |i| (i + 1) % count)].primary),
            "up" => Some(&self.rows[(index.unwrap_or(0) + count - 1) % count].primary),
            "left" => Some(&self.rows[index?].primary),
            "right" => self.rows[index?].secondary.as_ref(),
            "tab" => {
                let commands: Vec<_> = self.commands().collect();
                let i = commands.iter().position(|item| Some(*item) == current);
                let n = commands.len();
                let next = if shift {
                    (i.unwrap_or(0) + n - 1) % n
                } else {
                    i.map_or(0, |i| (i + 1) % n)
                };
                Some(commands[next])
            }
            _ => None,
        }
    }
}

pub(super) struct DockMenu {
    model: Entity<Model>,
    target: Target,
    focus: FocusHandle,
    controls: FocusPool<Command>,
    first: usize,
    wheel_delta: f32,
    pressed_at: Option<Size<Pixels>>,
}

impl Popover for DockMenu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl DockMenu {
    fn focused<'a>(&self, menu: &'a Menu, w: &Window) -> Option<&'a Command> {
        menu.commands()
            .find(|item| self.controls.get(item).is_some_and(|handle| handle.is_focused(w)))
    }

    fn scroll(&mut self, event: &ScrollEvent, stride: f32, max_first: usize, w: &mut Window, cx: &mut Context<Self>) {
        if event.modifiers.modified() {
            self.wheel_delta = 0.;
            return;
        }
        let delta = -event.delta.pixel_delta(px(stride)).y / px(stride);
        if self.wheel_delta.signum() != delta.signum() {
            self.wheel_delta = 0.;
        }
        self.wheel_delta += delta;
        let steps = self.wheel_delta.trunc() as isize;
        self.wheel_delta = self.wheel_delta.fract();
        self.move_list(steps, max_first, w, cx);
        cx.stop_propagation();
    }

    fn move_list(&mut self, steps: isize, last: usize, w: &mut Window, cx: &mut Context<Self>) {
        let next = self.first.saturating_add_signed(steps).min(last);
        if next != self.first {
            self.pressed_at = None;
            self.first = next;
            w.focus(&self.focus, cx);
            cx.notify();
        }
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.alt || mods.platform || mods.function || mods.control || (mods.shift && key.key != "tab") {
            return;
        }
        let Some(menu) = Menu::for_target(&self.target, self.model.read(cx), None) else {
            self.close(w, cx);
            return;
        };
        let current = self.focused(&menu, w);
        let text = self.model.read(cx).palette().text_size();
        let layout = Layout::fit(&menu, w.viewport_size(), text);
        let first = self.first.min(layout.last());
        let next = match (current, key.key.as_str(), mods.shift) {
            (None, "down" | "tab", false) => menu.rows.get(first).map(|row| &row.primary),
            (None, "up", false) | (None, "tab", true) => menu
                .rows
                .iter()
                .skip(first)
                .take(layout.visible)
                .next_back()
                .map(|row| &row.primary),
            _ => menu.step(current, &key.key, mods.shift),
        };
        if let Some(command) = next {
            self.wheel_delta = 0.;
            w.focus(&self.controls.handle(command.clone(), cx), cx);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn activate(&mut self, command: &Command, w: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let Some(menu) = Menu::for_target(&self.target, model.read(cx), None) else {
            self.close(w, cx);
            return;
        };
        if menu.row_index(command).is_none() {
            cx.notify();
            return;
        }
        if !(self.target == Target::Overflow && matches!(command, Command::Close(_)) && menu.rows.len() > 1) {
            self.close(w, cx);
        }
        match (command, &self.target) {
            (Command::Focus(address), _) => focus_window(&model, address, cx),
            (Command::Minimize(address), _) => minimize_window(&model, address, cx),
            (Command::Close(address), _) => close_window(&model, address, put_agent_surface_away, cx),
            (Command::Open, Target::App(id)) => activate_app(&model, id, cx),
            (Command::App(item), Target::App(id)) => match item {
                DockMenuItem::NewWindow => launch_app(&model, id, cx),
                DockMenuItem::KeepInDock => pin_app(&model, id, cx),
                DockMenuItem::RemoveFromDock => unpin_app(&model, id, cx),
                DockMenuItem::Quit => quit_app(&model, id, cx),
            },
            (Command::Open | Command::App(_), _) => {}
        }
    }

    fn control(
        &mut self,
        command: Command,
        label: String,
        p: Palette,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Stateful<Div> {
        let handle = self.controls.handle(command.clone(), cx);
        let active = handle.is_focused(w);
        let item = div()
            .id(SharedString::from(format!("dock-action-{command:?}")))
            .role(Role::Button)
            .aria_label(label)
            .track_focus(&handle)
            .flex()
            .items_center()
            .min_w_0()
            .rounded(px(7.))
            .cursor_pointer()
            .when(active, |d| {
                d.bg(rgb(crowbar_theme::mix(p.canvas, signal(p.ui), 0.14)))
                    .text_color(rgb(p.text))
                    .font_weight(p.interface.emphasis())
            })
            .when(!active, |d| d.hover(move |s| s.bg(rgb(p.surface))));
        let first = self.first;
        let size = w.viewport_size();
        let key = command.clone();
        item.on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
            if !event.is_keyboard()
                && event.click_count() == 1
                && this.pressed_at.take() == Some(size)
                && this.first == first
                && w.viewport_size() == size
            {
                this.activate(&command, w, cx);
            }
        }))
        .on_key_down(cx.listener(move |this, event, w, cx| {
            if is_activate_key(event) {
                cx.stop_propagation();
                this.activate(&key, w, cx);
            }
        }))
    }
}

impl DockMenu {
    fn row(
        &mut self,
        row: Row,
        height: f32,
        heading: &RowHeading,
        p: Palette,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Div {
        let current = row
            .commands()
            .any(|key| self.controls.get(key).is_some_and(|handle| handle.is_focused(w)));
        let label = row.label.replace(['\r', '\n'], " ");
        let mut name = dock::spoken(&label, row.agent, row.detail.as_deref());
        let compact = height < ROW_HEIGHT;
        let (label, aside) = match (heading, &row.glyph) {
            (
                RowHeading::Window,
                Some(Glyph::Window {
                    minimized, workspace, ..
                }),
            ) => {
                let caption = if *minimized { "Restore" } else { "Show window" };
                name = format!("{caption} · {name}");
                (caption.to_owned(), workspace.and_then(|_| row.aside(compact)))
            }
            (RowHeading::Shelf(place), _) => (label, Some(place.clone())),
            (RowHeading::SharedWorkspace, _) => (label, None),
            _ => (label, row.aside(compact)),
        };
        let secondary_target = (self.target == Target::Overflow || row.listed_window()).then(|| name.clone());
        let glyph = row.glyph.map(|kind| match kind {
            Glyph::Icon(kind, _) | Glyph::Window { icon: Some(kind), .. } => {
                let model = self.model.read(cx);
                let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(&model.preferences).into()));
                render_shelf_glyph(&kind, &model.apps, &model.icons, &mark, p, 17.)
            }
            Glyph::Window { minimized: true, .. } => div()
                .size(px(6.))
                .rounded_full()
                .border_1()
                .border_color(rgb(p.muted))
                .into_any_element(),
            Glyph::Window { focused: true, .. } => div()
                .w(px(11.))
                .h(px(3.))
                .rounded_full()
                .bg(rgb(signal(p.ui)))
                .into_any_element(),
            Glyph::Window { .. } => div().size(px(6.)).rounded_full().bg(rgb(p.muted)).into_any_element(),
        });
        let primary = self
            .control(row.primary, name, p, w, cx)
            .flex_1()
            .h(p.grow(height))
            .px(px(if compact { 6. } else { 9. }))
            .gap(px(if compact { 5. } else { 8. }))
            .when_some(glyph, |d, glyph| {
                d.child(
                    div()
                        .flex_none()
                        .size(px(17.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(glyph),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .debug_selector(|| format!("Dock item {label}"))
                            .truncate()
                            .child(label),
                    )
                    .when_some(row.detail.filter(|_| height > ROW_HEIGHT), |d, detail| {
                        d.child(
                            div()
                                .text_size(p.interface.px(11.5))
                                .text_color(rgb(p.muted))
                                .truncate()
                                .child(detail),
                        )
                    }),
            )
            .when_some(aside, |d, place| {
                d.child(
                    div()
                        .flex_none()
                        .text_size(p.interface.px(11.5))
                        .text_color(rgb(p.muted))
                        .debug_selector(|| place.clone())
                        .child(place),
                )
            });
        div()
            .group("dock-window-row")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(GAP))
            .child(primary)
            .when_some(row.secondary, |d, command| {
                let (label, glyph) = if matches!(command, Command::Minimize(_)) {
                    (
                        "Minimize",
                        div()
                            .w(px(10.))
                            .h(px(1.5))
                            .rounded_full()
                            .bg(rgb(p.text))
                            .into_any_element(),
                    )
                } else {
                    ("Close", p.icon(Icon::Close, p.text, 12.).into_any_element())
                };
                let context_action = matches!(command, Command::Close(_)) && !current;
                let name = secondary_target.map_or_else(|| label.to_owned(), |target| format!("{label} {target}"));
                d.child(
                    self.control(command, name, p, w, cx)
                        .when(context_action, |d| {
                            d.opacity(0.).group_hover("dock-window-row", |s| s.opacity(1.))
                        })
                        .flex_none()
                        .size(px(height.min(28.)))
                        .justify_center()
                        .child(glyph),
                )
            })
    }
}

impl Render for DockMenu {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let p = model.palette();
        let Some(mut menu) = Menu::for_target(&self.target, model, super::display_width(w, cx)) else {
            cx.defer_in(w, Self::close);
            return div().size_full().into_any_element();
        };
        let viewport = w.viewport_size();
        let width = f32::from(p.grow(menu.width)).min((f32::from(viewport.width) - 16.).max(1.));
        let layout = Layout::fit(&menu, viewport, p.text_size());
        let stride = f32::from(p.grow(layout.row)) + GAP;
        let left = (f32::from(viewport.width) / 2. + menu.offset - width / 2.)
            .clamp(8., (f32::from(viewport.width) - width - 8.).max(8.));
        let focused = self.focused(&menu, w).and_then(|command| menu.row_index(command));
        if focused.is_none() && !self.focus.is_focused(w) {
            w.focus(&self.focus, cx);
        }
        let first = layout.reveal(self.first, focused);
        if self.first != first || self.pressed_at.is_some_and(|size| size != viewport) {
            self.pressed_at = None;
        }
        self.first = first;
        let limited = layout.last() > 0;
        if !layout.compact && !matches!(self.target, Target::Window(_)) {
            menu.describe_range(self.first, layout.visible, layout.split);
            if limited && self.target == Target::Overflow {
                menu.title = Some("Minimized".into());
            }
        }
        self.controls.retain(|command| menu.row_index(command).is_some());
        let heading = self.heading(&menu, layout, p, cx);
        let row_heading = match (&self.target, layout.compact) {
            (Target::App(_), true) if menu.title.is_none() => RowHeading::Window,
            (Target::Window(_), true) if limited => menu.context.map_or(RowHeading::Standard, RowHeading::Shelf),
            (Target::Overflow, true) if !limited && menu.context.is_some() => RowHeading::SharedWorkspace,
            _ => RowHeading::Standard,
        };
        let actions = menu.rows.split_off(layout.split);
        let mut list =
            div()
                .id("dock-menu-rows")
                .flex()
                .flex_col()
                .gap(px(GAP))
                .when(limited && !layout.compact, |d| {
                    d.on_scroll(cx.listener(move |this, event, w, cx| {
                        this.scroll(event, stride, layout.last(), w, cx);
                    }))
                });
        for row in menu.rows.into_iter().skip(self.first).take(layout.visible) {
            list = list.child(self.row(row, layout.row, &row_heading, p, w, cx));
        }
        let mut panel = div()
            .id("dock-menu")
            .debug_selector(|| "Dock menu panel".into())
            .absolute()
            .left(px(left))
            .bottom(px(DOCK_HEIGHT + layout.edge))
            .w(px(width))
            .p(px(layout.padding))
            .flex()
            .flex_col()
            .gap(px(if layout.compact { GAP } else { 4. }))
            .rounded(px(12.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.21)))
            .text_color(rgb(p.text))
            .text_size(p.interface.px(13.))
            .line_height(p.interface.line(17.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when(limited && layout.compact, |d| {
                d.on_scroll(cx.listener(move |this, event, w, cx| {
                    this.scroll(event, stride, layout.last(), w, cx);
                }))
            })
            .when_some(heading, ParentElement::child)
            .child(list);
        if !actions.is_empty() {
            let mut group = div().flex_none().mt(px(4.)).flex().flex_col().gap(px(GAP));
            for row in actions {
                group = group.child(self.row(row, ROW_HEIGHT, &RowHeading::Standard, p, w, cx));
            }
            panel = panel.child(group);
        }
        div()
            .id("dock-menu-backdrop")
            .key_context("DockMenu")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font(p.interface.font())
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .capture_any_mouse_down(cx.listener(|this, event: &MouseDownEvent, w, _| {
                this.pressed_at = (event.button == MouseButton::Left).then(|| w.viewport_size());
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
            .into_any_element()
    }
}

fn toggle(model: Entity<Model>, target: Target, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if open.is_some_and(ActivePopover::is::<DockMenu>) {
        return;
    }
    let Some(menu) = Menu::for_target(&target, model.read(cx), None) else {
        return;
    };
    let Some(first) = menu.rows.into_iter().next() else {
        return;
    };
    let menu_for = target.clone();
    let namespace = match &target {
        Target::App(_) => "dock-menu",
        Target::Window(_) => "dock-shelf-menu",
        Target::Overflow => "dock-minimized",
        Target::Applications => return,
    };
    let owner = model.clone();
    let result = cx.open_window(
        layer(
            namespace,
            Layer::Overlay,
            Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
            0.,
            0.,
            Some(-1.),
            KeyboardInteractivity::Exclusive,
        ),
        move |w, cx| {
            let mut controls = FocusPool::new();
            w.focus(&controls.handle(first.primary, cx), cx);
            cx.new(|cx| DockMenu {
                model: owner,
                focus: cx.focus_handle(),
                controls,
                first: 0,
                wheel_delta: 0.,
                pressed_at: None,
                target,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
                m.dock_menu_for = Some(menu_for);
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the dock menu: {e}"),
    }
}

pub(crate) fn toggle_dock_menu(model: Entity<Model>, id: String, cx: &mut App) {
    toggle(model, Target::App(id), cx);
}

pub(super) fn toggle_shelf_menu(model: Entity<Model>, address: String, cx: &mut App) {
    toggle(model, Target::Window(address), cx);
}

pub(crate) fn toggle_minimized_overflow(model: Entity<Model>, cx: &mut App) {
    toggle(model, Target::Overflow, cx);
}
