// SPDX-License-Identifier: MIT
use super::{DockMenuItem, Target, dock_menu_items, dock_menu_window_subtitle, dock_menu_windows, render_shelf_glyph};
use crate::{
    dock::{self, ShelfIcon},
    drawer::{bar_mark_asset, put_agent_surface_away},
    model::{
        ActivePopover, Model, Popover, activate_app, clear_active_popover_if, close_active_popover, close_window,
        focus_window, launch_app, minimize_window, pin_app, quit_app, unpin_app,
    },
    theme::Palette,
    ui::{Close, DOCK_HEIGHT, icon, layer},
};
use crowbar_ui::{FocusPool, bind_activate, compact::signal};
use gpui::{
    layer_shell::{Anchor, KeyboardInteractivity, Layer},
    prelude::*,
    *,
};

#[derive(Clone, Debug, Eq, PartialEq, Hash)]
enum Command {
    Open,
    App(DockMenuItem),
    Focus(String),
    Minimize(String),
    Close(String),
}

struct Row {
    label: String,
    detail: Option<String>,
    glyph: Option<ShelfIcon>,
    primary: Command,
    secondary: Option<Command>,
}

impl Row {
    fn action(label: impl Into<String>, command: Command) -> Self {
        Self {
            label: label.into(),
            detail: None,
            glyph: None,
            primary: command,
            secondary: None,
        }
    }

    fn commands(&self) -> impl Iterator<Item = &Command> {
        std::iter::once(&self.primary).chain(self.secondary.as_ref())
    }
}

const ROW_HEIGHT: f32 = 32.;
const DETAIL_HEIGHT: f32 = 46.;
const GAP: f32 = 2.;

struct Menu {
    title: Option<String>,
    context: Option<String>,
    rows: Vec<Row>,
    width: f32,
}

impl Menu {
    fn for_target(target: &Target, model: &Model) -> Option<Self> {
        match target {
            Target::App(id) => return Self::app(id, model),
            Target::Applications => return None,
            Target::Window(_) | Target::Overflow => {}
        }
        let entries = dock::minimized_shelf_entries(
            &model.dock.pins,
            &model.apps,
            &model.dock.minimized_order,
            &model.snapshot,
        );
        let (visible, overflow) = dock::shelf_split(&entries);
        if let Target::Window(address) = target {
            let entry = visible.iter().find(|entry| entry.address == *address)?;
            return Some(Self {
                title: Some(entry.title.clone()),
                context: Some(entry.place.clone()),
                rows: vec![
                    Row::action("Restore", Command::Focus(address.clone())),
                    Row::action("Close", Command::Close(address.clone())),
                ],
                width: 232.,
            });
        }
        if overflow.is_empty() {
            return None;
        }
        Some(Self {
            title: Some(format!("{} more minimized", overflow.len())),
            context: None,
            rows: overflow
                .iter()
                .map(|entry| Row {
                    label: entry.title.clone(),
                    detail: Some(entry.place.clone()),
                    glyph: Some(entry.icon.clone()),
                    primary: Command::Focus(entry.address.clone()),
                    secondary: Some(Command::Close(entry.address.clone())),
                })
                .collect(),
            width: 280.,
        })
    }

    fn app(id: &str, model: &Model) -> Option<Self> {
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
            open.glyph = Some(ShelfIcon::App(app.id.clone()));
            rows.push(open);
        }
        for win in listed {
            let detail = dock_menu_window_subtitle(&win).or_else(|| win.focused.then(|| "Current window".into()));
            rows.push(Row {
                label: win.title,
                detail,
                glyph: (windows.len() == 1).then(|| ShelfIcon::App(app.id.clone())),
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
            title,
            context: None,
            rows,
            width: if running { 256. } else { 204. },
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

    fn shared_detail(&self) -> Option<&str> {
        let windows = &self.rows[..self.actions_start()];
        let detail = windows.first()?.detail.as_deref()?;
        (windows.len() > 1 && windows.iter().all(|row| row.detail.as_deref() == Some(detail))).then_some(detail)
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
    offset: f32,
    focus: FocusHandle,
    controls: FocusPool<Command>,
    scroll: ScrollHandle,
    focused_row: Option<(usize, Pixels)>,
}

impl Popover for DockMenu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        self.model.update(cx, |m, _| m.dock_menu_for = None);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl DockMenu {
    fn focused<'a>(&self, menu: &'a Menu, w: &Window) -> Option<&'a Command> {
        menu.commands()
            .find(|item| self.controls.get(item).is_some_and(|handle| handle.is_focused(w)))
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.alt || mods.platform || mods.function || mods.control || (mods.shift && key.key != "tab") {
            return;
        }
        let Some(menu) = Menu::for_target(&self.target, self.model.read(cx)) else {
            self.close(w, cx);
            return;
        };
        let current = self.focused(&menu, w);
        if let Some(command) = menu.step(current, &key.key, mods.shift) {
            w.focus(&self.controls.handle(command.clone(), cx), cx);
            cx.stop_propagation();
            cx.notify();
        }
    }

    fn activate(&mut self, command: &Command, w: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        let Some(menu) = Menu::for_target(&self.target, model.read(cx)) else {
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
        match command {
            Command::Focus(address) => focus_window(&model, address, cx),
            Command::Minimize(address) => minimize_window(&model, address, cx),
            Command::Close(address) => close_window(&model, address, put_agent_surface_away, cx),
            Command::Open | Command::App(_) => {
                let Target::App(id) = &self.target else { return };
                match command {
                    Command::Open => activate_app(&model, id, cx),
                    Command::App(DockMenuItem::NewWindow) => launch_app(&model, id, cx),
                    Command::App(DockMenuItem::KeepInDock) => pin_app(&model, id, cx),
                    Command::App(DockMenuItem::RemoveFromDock) => unpin_app(&model, id, cx),
                    Command::App(DockMenuItem::Quit) => quit_app(&model, id, cx),
                    _ => {}
                }
            }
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
                    .text_color(rgb(signal(p.ui)))
            })
            .when(!active, |d| d.hover(move |s| s.bg(rgb(p.surface))));
        let view = cx.weak_entity();
        bind_activate(item, true, move |w, cx| {
            let _ = view.update(cx, |this, cx| this.activate(&command, w, cx));
        })
    }
}

impl DockMenu {
    fn row(&mut self, row: Row, height: f32, p: Palette, w: &Window, cx: &mut Context<Self>) -> Div {
        let current = row
            .commands()
            .any(|key| self.controls.get(key).is_some_and(|handle| handle.is_focused(w)));
        let label = row.label.replace(['\r', '\n'], " ");
        let name = row
            .detail
            .as_ref()
            .map_or_else(|| label.clone(), |detail| format!("{label} · {detail}"));
        let glyph = row.glyph.map(|kind| {
            let model = self.model.read(cx);
            let mark = ImageSource::Resource(Resource::Embedded(bar_mark_asset(&model.preferences).into()));
            render_shelf_glyph(&kind, &model.apps, &model.icons, &mark, p.text, 17.)
        });
        let primary = self
            .control(row.primary, name, p, w, cx)
            .flex_1()
            .h(px(height))
            .px(px(9.))
            .gap(px(8.))
            .when_some(glyph, |d, glyph| d.child(div().flex_none().size(px(17.)).child(glyph)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().child(label))
                    .when_some(row.detail.filter(|_| height > ROW_HEIGHT), |d, detail| {
                        d.child(
                            div()
                                .text_size(px(11.5))
                                .text_color(rgb(p.muted))
                                .truncate()
                                .child(detail),
                        )
                    }),
            );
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
                    ("Close", icon("close", p.text, 12.).into_any_element())
                };
                let context_action = matches!(command, Command::Close(_)) && !current;
                d.child(
                    self.control(command, label.into(), p, w, cx)
                        .when(context_action, |d| {
                            d.opacity(0.).group_hover("dock-window-row", |s| s.opacity(1.))
                        })
                        .flex_none()
                        .size(px(28.))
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
        let Some(mut menu) = Menu::for_target(&self.target, model) else {
            cx.defer_in(w, Self::close);
            return div().size_full().into_any_element();
        };
        let viewport = w.viewport_size();
        let width = menu.width.min((f32::from(viewport.width) - 16.).max(1.));
        let split = menu.actions_start();
        let action_count = menu.rows.len() - split;
        let shared = menu.shared_detail().map(str::to_owned);
        let row_height = if shared.is_none() && menu.rows[..split].iter().any(|row| row.detail.is_some()) {
            DETAIL_HEIGHT
        } else {
            ROW_HEIGHT
        };
        if let Some(detail) = shared {
            menu.context = Some(if detail == "Minimized" {
                format!("{split} minimized")
            } else {
                detail
            });
        }
        let stride = row_height + GAP;
        let fixed = DOCK_HEIGHT + 64. + action_count as f32 * (ROW_HEIGHT + GAP);
        let room = (f32::from(viewport.height) - fixed).clamp(stride, 360.);
        let height = (room / stride).floor() * stride - GAP;
        let left = (f32::from(viewport.width) / 2. + self.offset - width / 2.)
            .clamp(8., (f32::from(viewport.width) - width - 8.).max(8.));
        let focused = self
            .focused(&menu, w)
            .and_then(|command| menu.row_index(command))
            .map(|row| (row, px(height)));
        if let Some((row, _)) = focused {
            if row < split {
                if self.focused_row != focused {
                    self.scroll.scroll_to_item(row);
                } else if row < self.scroll.top_item() || row > self.scroll.bottom_item() {
                    w.focus(&self.focus, cx);
                }
            }
        } else if !self.focus.is_focused(w) {
            w.focus(&self.focus, cx);
        }
        self.focused_row = focused;
        self.controls.retain(|command| menu.row_index(command).is_some());
        let actions = menu.rows.split_off(split);
        let mut list = div()
            .id("dock-menu-rows")
            .track_scroll(&self.scroll)
            .max_h(px(height))
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(GAP));
        for row in menu.rows {
            list = list.child(self.row(row, row_height, p, w, cx));
        }
        let mut panel = div()
            .id("dock-menu")
            .absolute()
            .left(px(left))
            .bottom(px(DOCK_HEIGHT + 6.))
            .w(px(width))
            .p(px(6.))
            .flex()
            .flex_col()
            .gap(px(4.))
            .rounded(px(12.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.21)))
            .text_color(rgb(p.text))
            .text_size(px(13.))
            .line_height(px(17.))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .when_some(menu.title, |d, title| {
                d.child(
                    div()
                        .px(px(9.))
                        .py(px(4.))
                        .flex()
                        .gap(px(8.))
                        .items_center()
                        .text_size(px(12.))
                        .text_color(rgb(p.muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .font_weight(FontWeight::SEMIBOLD)
                                .truncate()
                                .child(title.replace(['\r', '\n'], " ")),
                        )
                        .when_some(menu.context, |d, detail| {
                            d.child(div().flex_none().text_size(px(11.5)).child(detail))
                        }),
                )
            })
            .child(list);
        if !actions.is_empty() {
            let mut group = div().flex_none().flex().flex_col().gap(px(GAP));
            for row in actions {
                group = group.child(self.row(row, ROW_HEIGHT, p, w, cx));
            }
            panel = panel.child(group);
        }
        div()
            .id("dock-menu-backdrop")
            .key_context("DockMenu")
            .track_focus(&self.focus)
            .size_full()
            .relative()
            .font_family(crowbar_ui::FONT_UI)
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_key_down(cx.listener(Self::key))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .on_mouse_down(MouseButton::Middle, cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(panel)
            .into_any_element()
    }
}

fn toggle(model: Entity<Model>, target: Target, offset: f32, cx: &mut App) {
    let open = model.read(cx).active_popover;
    close_active_popover(&model, cx);
    if open.is_some_and(ActivePopover::is::<DockMenu>) {
        return;
    }
    let Some(menu) = Menu::for_target(&target, model.read(cx)) else {
        return;
    };
    let Some(first) = menu.rows.into_iter().next() else {
        return;
    };
    let (namespace, app) = match &target {
        Target::App(id) => ("dock-menu", Some(id.clone())),
        Target::Window(_) => ("dock-shelf-menu", None),
        Target::Overflow => ("dock-minimized", None),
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
                scroll: ScrollHandle::new(),
                focused_row: None,
                target,
                offset,
            })
        },
    );
    match result {
        Ok(w) => {
            model.update(cx, |m, _| {
                m.active_popover = Some(ActivePopover::new(w));
                m.dock_menu_for = app;
            });
            cx.refresh_windows();
        }
        Err(e) => log::error!("Opening the dock menu: {e}"),
    }
}

pub(crate) fn toggle_dock_menu(model: Entity<Model>, id: String, offset: f32, cx: &mut App) {
    toggle(model, Target::App(id), offset, cx);
}

pub(super) fn toggle_shelf_menu(model: Entity<Model>, address: String, offset: f32, cx: &mut App) {
    toggle(model, Target::Window(address), offset, cx);
}

pub(crate) fn toggle_minimized_overflow(model: Entity<Model>, offset: f32, cx: &mut App) {
    toggle(model, Target::Overflow, offset, cx);
}
