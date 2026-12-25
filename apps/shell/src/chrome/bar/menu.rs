// SPDX-License-Identifier: MIT

use super::{Group, Layout, Workspaces, open_updates, updates_ready};
use crate::{
    agent_workspaces, appearance, drawer, launcher,
    model::{ActivePopover, Model, Popover, clear_active_popover_if, close_active_popover},
    quick_settings,
    ui::{Close, bar_strip, icon, layer},
};
use crowbar_theme::typography::TextSize;
use crowbar_ui::{FocusPool, Icon, compact::signal, is_activate_key};
use gpui::{layer_shell::Anchor, layer_shell::*, prelude::*, *};

const LABELED_TOOLS: usize = 2;

#[derive(Clone, Debug, Eq, Hash, PartialEq)]
enum Action {
    Workspace(i32),
    Thread(String),
    Apps,
    Updates,
    Agent,
    Themes,
    Lock,
    Settings,
}

impl Action {
    fn icon(&self, p: crate::theme::Palette) -> Option<(&'static str, Svg)> {
        let symbol = match self {
            Self::Apps => Icon::Apps,
            Self::Updates => Icon::Refresh,
            Self::Themes => Icon::Palette,
            Self::Lock => Icon::Lock,
            Self::Agent => return Some(("robot", icon("robot", p.text, 14.))),
            Self::Settings => Icon::Settings,
            Self::Workspace(_) | Self::Thread(_) => return None,
        };
        Some((symbol.name(), p.icon(symbol, p.text, 14.)))
    }
}

struct Row {
    action: Action,
    title: String,
    selected: bool,
    attention: bool,
}

impl Row {
    fn tool(action: Action, title: &str) -> Self {
        Self {
            action,
            title: title.to_string(),
            selected: false,
            attention: false,
        }
    }
}

fn rows(m: &Model, width: Pixels) -> Vec<Row> {
    let spaces = Workspaces::read(m);
    let Layout { group, updates, .. } = spaces.layout(m, f32::from(width));
    let Workspaces { numbered, threads } = spaces;
    let mut rows: Vec<_> = numbered
        .into_iter()
        .map(|ws| Row {
            action: Action::Workspace(ws.id),
            title: ws.label(),
            selected: ws.selected,
            attention: ws.attention,
        })
        .collect();
    rows.extend(threads.into_iter().map(|chip| Row {
        action: Action::Thread(chip.thread),
        title: format!("Agent · {}", chip.title),
        selected: chip.visiting,
        attention: chip.using,
    }));
    if group == Group::All {
        rows.push(Row::tool(Action::Apps, "Applications"));
    }
    if m.updates_ready > 0 && !updates {
        rows.push(Row::tool(Action::Updates, &updates_ready(m.updates_ready)));
    }
    if group == Group::All {
        rows.push(Row::tool(Action::Agent, "Agent"));
    }
    if matches!(group, Group::Tools | Group::All) {
        rows.push(Row::tool(Action::Themes, "Quick Themes"));
        rows.push(Row::tool(Action::Lock, "Lock"));
    }
    if group == Group::All {
        rows.push(Row::tool(Action::Settings, "Quick Settings"));
    }
    rows
}

struct Grid {
    width: Pixels,
    count: usize,
    columns: usize,
    groups: usize,
    first_tool: usize,
}

impl Grid {
    fn new(rows: &[Row], viewport: Pixels, text: TextSize) -> Self {
        let count = rows
            .iter()
            .take_while(|row| matches!(row.action, Action::Workspace(_)))
            .count();
        let desired = if count == rows.len() {
            (count as f32 * 32. + 10.).min(298.)
        } else {
            text.grow(236.)
        };
        let width = (viewport - px(12.)).clamp(px(1.), px(desired));
        let capacity = (f32::from(width - px(10.)) / 32.).floor().max(1.) as usize;
        let groups = count.div_ceil(capacity).max(1);
        let columns = count.div_ceil(groups).max(1);
        let first_tool = rows
            .iter()
            .take_while(|row| matches!(row.action, Action::Workspace(_) | Action::Thread(_)))
            .count();
        Self {
            width,
            count,
            columns,
            groups,
            first_tool,
        }
    }

    fn line(&self, i: usize) -> usize {
        if i < self.count {
            i / self.columns
        } else {
            self.groups + i.min(self.first_tool) - self.count
        }
    }

    fn vertical(&self, i: usize, down: bool, len: usize) -> Option<usize> {
        if i >= self.first_tool {
            return Some(if down { 0 } else { self.first_tool - 1 });
        }
        if i >= self.count || (self.groups == 1 && self.count == len) {
            return None;
        }
        let line = i / self.columns;
        let col = i % self.columns;
        let to = match (down, line) {
            (true, line) if line + 1 < self.groups => (i + self.columns).min(self.count - 1),
            (true, _) if self.count < len => self.count,
            (true, _) => col,
            (false, 0) if self.count < len => len - 1,
            (false, 0) => ((self.groups - 1) * self.columns + col).min(self.count - 1),
            (false, _) => i - self.columns,
        };
        Some(to)
    }
}

pub(super) struct Menu {
    model: Entity<Model>,
    focus: FocusHandle,
    controls: FocusPool<Action>,
    scroll: ScrollHandle,
}

impl Popover for Menu {
    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        clear_active_popover_if(&self.model, ActivePopover::is::<Self>, cx);
        window.remove_window();
        cx.refresh_windows();
    }
}

impl Menu {
    /// Puts the menu of a thread's windows, if it has any, in this one's place.
    fn show_windows(&mut self, thread: &str, left: f32, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        if !agent_workspaces::thread_has_windows(&model.read(cx).snapshot, thread) {
            return;
        }
        self.close(window, cx);
        agent_workspaces::toggle_menu(model, thread.into(), left, cx);
    }

    fn activate(&mut self, action: &Action, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.model.clone();
        if !rows(model.read(cx), window.viewport_size().width)
            .iter()
            .any(|row| row.action == *action)
        {
            return;
        }
        let width = f32::from(window.viewport_size().width);
        let display = window.display(cx).map(|d| d.id());
        self.close(window, cx);
        match action {
            Action::Workspace(id) => model.read(cx).compositor.focus_workspace(*id),
            Action::Thread(thread) => model.read(cx).compositor.show_agent_workspace(thread.clone()),
            Action::Apps => launcher::toggle_applications(model, cx),
            Action::Updates => open_updates(model.read(cx)),
            Action::Agent => drawer::toggle_from_bar(&model, width, display, cx),
            Action::Themes => appearance::toggle_theme_switcher(model, cx),
            Action::Lock => model.read(cx).compositor.lock(true),
            Action::Settings => quick_settings::toggle(model, cx),
        }
    }

    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let key = &event.keystroke;
        let mods = key.modifiers;
        if mods.control || mods.alt || mods.platform || mods.function || (mods.shift && key.key != "tab") {
            return;
        }
        match key.key.as_str() {
            "tab" if mods.shift => w.focus_prev(cx),
            "tab" | "right" => w.focus_next(cx),
            "left" => w.focus_prev(cx),
            "up" | "down" => {
                let model = self.model.read(cx);
                let rows = rows(model, w.viewport_size().width);
                let grid = Grid::new(&rows, w.viewport_size().width, model.palette().text_size());
                let down = key.key == "down";
                let next = rows
                    .iter()
                    .position(|r| self.controls.get(&r.action).is_some_and(|h| h.is_focused(w)))
                    .and_then(|i| grid.vertical(i, down, rows.len()))
                    .and_then(|i| rows.get(i));
                if let Some(row) = next {
                    w.focus(&self.controls.handle(row.action.clone(), cx), cx);
                } else if down {
                    w.focus_next(cx);
                } else {
                    w.focus_prev(cx);
                }
            }
            "home" | "end" => {
                let rows = rows(self.model.read(cx), w.viewport_size().width);
                if let Some(row) = if key.key == "home" { rows.first() } else { rows.last() } {
                    w.focus(&self.controls.handle(row.action.clone(), cx), cx);
                }
            }
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }
}

fn shortcut(
    (symbol, glyph): (&'static str, Svg),
    title: String,
    labeled: bool,
    focused: bool,
    p: crate::theme::Palette,
) -> Stateful<Div> {
    let accent = signal(p.ui);
    let item = div()
        .id(format!("bar-tool-{symbol}"))
        .role(Role::MenuItem)
        .aria_label(title.clone())
        .flex()
        .items_center()
        .justify_center()
        .h(px(26.))
        .gap(px(4.))
        .rounded(px(5.))
        .border_1()
        .border_color(transparent_black())
        .cursor_pointer()
        .text_color(rgb(p.text))
        .child(glyph)
        .when(focused, |d| {
            d.border_dashed()
                .border_color(rgb(accent))
                .bg(rgb(crowbar_theme::mix(p.canvas, accent, 0.1)))
        })
        .when(!focused, |d| d.hover(move |s| s.bg(rgb(p.surface))));
    if labeled {
        item.h(p.grow(26.))
            .px(px(5.))
            .min_w_0()
            .text_size(p.interface.px(11.5))
            .child(div().min_w_0().truncate().child(title))
    } else {
        crate::ui::hint(item.w(px(30.)), title, p)
    }
}

impl Render for Menu {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let size = w.viewport_size();
        let m = self.model.read(cx);
        let p = m.palette();
        let top = px(bar_strip(p, size.width.into()) + 4.);
        let accent = signal(p.ui);
        let rows = rows(m, size.width);
        let grid = Grid::new(&rows, size.width, p.text_size());
        let labeled = rows.len() - grid.first_tool <= LABELED_TOOLS;
        let mut tools = Vec::new();
        let mut numbers = Vec::new();
        let mut list = div()
            .id("bar-choices")
            .flex()
            .flex_col()
            .gap(px(2.))
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .on_scroll(cx.listener(|this, _: &ScrollEvent, w, cx| {
                if this.scroll.max_offset().y > px(0.) {
                    w.focus(&this.focus, cx);
                    cx.notify();
                }
            }));
        if !self.focus.is_focused(w)
            && !rows
                .iter()
                .any(|r| self.controls.get(&r.action).is_some_and(|h| h.is_focused(w)))
        {
            w.focus(&self.focus, cx);
        }
        self.controls.retain(|id| rows.iter().any(|r| &r.action == id));
        for (i, row) in rows.into_iter().enumerate() {
            let action = row.action;
            let handle = self.controls.handle(action.clone(), cx);
            let focused = handle.is_focused(w);
            if focused {
                self.scroll.scroll_to_item(grid.line(i));
            }
            let keyboard = action.clone();
            let ink = if row.selected { accent } else { p.text };
            let item = if let Some(symbol) = action.icon(p) {
                shortcut(symbol, row.title, labeled, focused, p)
            } else if let Action::Workspace(id) = &action {
                super::Workspace::from_model(self.model.read(cx), *id)
                    .chip(p, Role::MenuItemRadio)
                    .w(px(30.))
                    .h(p.grow(28.))
                    .text_size(p.interface.px(12.5))
                    .when(focused, |d| {
                        d.border_1()
                            .border_dashed()
                            .border_color(rgb(if row.selected { p.on_accent } else { accent }))
                    })
            } else {
                div()
                    .id(format!("bar-row-{action:?}"))
                    .role(Role::MenuItemRadio)
                    .aria_label(if row.attention {
                        format!("{}, in use", row.title)
                    } else {
                        row.title.clone()
                    })
                    .aria_toggled(if row.selected { Toggled::True } else { Toggled::False })
                    .flex()
                    .flex_none()
                    .items_center()
                    .h(p.grow(29.))
                    .px(px(7.))
                    .gap(px(6.))
                    .rounded(px(6.))
                    .border_1()
                    .border_color(transparent_black())
                    .cursor_pointer()
                    .text_color(rgb(ink))
                    .when(row.selected, |d| d.font_weight(p.interface.emphasis()))
                    .when(focused, |d| {
                        d.border_dashed()
                            .border_color(rgb(accent))
                            .bg(rgb(crowbar_theme::mix(p.canvas, accent, 0.1)))
                    })
                    .when(!focused, |d| d.hover(move |s| s.bg(rgb(p.surface))))
                    .child(div().flex_1().min_w_0().truncate().child(row.title))
                    .when(row.attention, |d| {
                        d.child(div().size(px(5.)).rounded_full().bg(rgb(accent)))
                    })
                    .when(row.selected, |d| d.child(p.icon(Icon::Check, ink, 14.)))
            };
            let item = item
                .track_focus(&handle)
                .when_some(
                    match &action {
                        Action::Thread(id) => Some(id.clone()),
                        _ => None,
                    },
                    |d, thread| {
                        let from_keys = thread.clone();
                        d.on_mouse_down(
                            MouseButton::Right,
                            cx.listener(move |this, event: &MouseDownEvent, w, cx| {
                                this.show_windows(&thread, f32::from(event.position.x), w, cx);
                            }),
                        )
                        .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                            let key = &event.keystroke;
                            let shift = gpui::Modifiers::shift();
                            if key.key == "menu" || (key.key == "f10" && key.modifiers == shift) {
                                cx.stop_propagation();
                                this.show_windows(&from_keys, 0., w, cx);
                            }
                        }))
                    },
                )
                .on_any_mouse_down(|_, w, _| w.prevent_default())
                .on_key_down(cx.listener(move |this, event: &KeyDownEvent, w, cx| {
                    if is_activate_key(event) {
                        cx.stop_propagation();
                        this.activate(&keyboard, w, cx);
                    }
                }))
                .on_click(cx.listener(move |this, event: &ClickEvent, w, cx| {
                    if !event.is_keyboard() && event.click_count() == 1 {
                        this.activate(&action, w, cx);
                    }
                }));
            if i >= grid.first_tool {
                tools.push(item);
            } else if i < grid.count {
                numbers.push(item);
                if numbers.len() == grid.columns || i + 1 == grid.count {
                    list = list.child(
                        div()
                            .flex()
                            .flex_none()
                            .gap(px(2.))
                            .px(((grid.width - px(10. + grid.columns as f32 * 32.)) / 2.).max(px(0.)))
                            .children(std::mem::take(&mut numbers)),
                    );
                }
            } else {
                list = list.child(item);
            }
        }
        if !tools.is_empty() {
            list = list.child(
                div()
                    .flex_none()
                    .max_w_full()
                    .flex()
                    .justify_center()
                    .gap(px(4.))
                    .children(tools),
            );
        }
        div()
            .id("workspace-backdrop")
            .key_context("Workspaces")
            .track_focus(&self.focus)
            .size_full()
            .pt(top)
            .pl(px(6.))
            .flex()
            .items_start()
            .font(p.interface.font())
            .text_size(p.interface.px(12.5))
            .line_height(p.interface.line(17.))
            .on_key_down(cx.listener(Self::key))
            .on_action(cx.listener(|this, _: &Close, w, cx| this.close(w, cx)))
            .on_any_mouse_down(cx.listener(|this, _, w, cx| this.close(w, cx)))
            .child(
                div()
                    .id("workspace-menu")
                    .role(Role::Menu)
                    .aria_label("Workspaces")
                    .flex()
                    .flex_col()
                    .w(grid.width)
                    .max_h((size.height - top - px(6.)).max(px(42.)))
                    .rounded(px(10.))
                    .p(px(5.))
                    .bg(rgb(p.canvas))
                    .border_1()
                    .border_color(rgb(crowbar_theme::mix(p.canvas, p.text, 0.21)))
                    .on_any_mouse_down(|_, _, cx| cx.stop_propagation())
                    .child(list),
            )
    }
}

pub(super) fn toggle(model: Entity<Model>, cx: &mut App) {
    let open = model.read(cx).popover::<Menu>().is_some();
    close_active_popover(&model, cx);
    if open {
        return;
    }
    let target = model.clone();
    let options = layer(
        "workspaces",
        Layer::Overlay,
        Anchor::TOP | Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT,
        0.,
        0.,
        Some(-1.),
        KeyboardInteractivity::Exclusive,
    );
    match cx.open_window(options, move |w, cx| {
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        cx.new(|_| Menu {
            model: target,
            focus,
            controls: FocusPool::new(),
            scroll: ScrollHandle::new(),
        })
    }) {
        Ok(handle) => {
            model.update(cx, |m, _| m.active_popover = Some(ActivePopover::new(handle)));
            cx.refresh_windows();
        }
        Err(error) => log::error!("Opening the workspace menu: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::{Action, shortcut};
    use crate::theme::Palette;
    use crowbar_theme::builtin::{nullkeel_dark, nullkeel_light};
    use gpui::{Styled, rgb};

    #[test]
    fn folded_shortcut_labels_use_the_desktop_text_color() {
        for theme in [nullkeel_dark(), nullkeel_light()] {
            let palette = Palette::from_theme(&theme);
            for focused in [false, true] {
                let mut button = shortcut(
                    Action::Lock.icon(palette).unwrap(),
                    "Lock".into(),
                    true,
                    focused,
                    palette,
                );
                assert_eq!(button.text_style().color, Some(rgb(palette.text).into()));
            }
        }
    }
}
