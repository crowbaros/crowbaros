// SPDX-License-Identifier: MIT

use super::{Action, Key, Studio, controls::RADIUS};
use crowbar_ui::{Icon, UiPalette, is_activate_key};
use gpui::{prelude::*, *};

const ROW: f32 = 32.;
const EDGE: f32 = 8.;

#[derive(Clone)]
pub(super) struct Item {
    pub(super) icon: Icon,
    pub(super) label: String,
    pub(super) shortcut: &'static str,
    pub(super) action: Action,
    pub(super) enabled: bool,
    pub(super) apart: bool,
    pub(super) chosen: Option<bool>,
}

impl Item {
    pub(super) fn new(icon: Icon, label: impl Into<String>, shortcut: &'static str, action: Action) -> Self {
        Self {
            icon,
            label: label.into(),
            shortcut,
            action,
            enabled: true,
            apart: false,
            chosen: None,
        }
    }

    pub(super) fn enabled(self, enabled: bool) -> Self {
        Self { enabled, ..self }
    }

    pub(super) fn apart(self) -> Self {
        Self { apart: true, ..self }
    }

    pub(super) fn chosen(self, chosen: bool) -> Self {
        Self {
            icon: if chosen { Icon::Check } else { self.icon },
            chosen: Some(chosen),
            ..self
        }
    }
}

pub(super) struct Menu {
    pub(super) opener: Key,
    name: &'static str,
    items: Vec<Item>,
    at: usize,
    focus: FocusHandle,
    scroll: ScrollHandle,
    drawn: bool,
}

impl Menu {
    pub(super) fn open(s: &mut Studio, opener: Key, name: &'static str, w: &mut Window, cx: &mut Context<Studio>) {
        if s.menu.as_ref().is_some_and(|menu| menu.opener == opener) {
            Self::close(s, w, cx);
            return;
        }
        let items = super::menu_items(s, &opener);
        let focus = cx.focus_handle();
        focus.focus(w, cx);
        s.menu = Some(Self {
            opener,
            name,
            at: items.iter().position(|item| item.enabled).unwrap_or(0),
            items,
            focus,
            scroll: ScrollHandle::new(),
            drawn: false,
        });
        cx.notify();
    }

    pub(super) fn close(s: &mut Studio, w: &mut Window, cx: &mut Context<Studio>) {
        if let Some(menu) = s.menu.take() {
            s.focus_on(menu.opener, w, cx);
            cx.notify();
        }
    }

    pub(super) fn settle(s: &mut Studio, cx: &mut Context<Studio>) -> Option<Deferred> {
        s.menu.take_if(|menu| !std::mem::take(&mut menu.drawn));
        s.menu.is_some().then(|| backdrop(cx))
    }

    fn step(&mut self, back: bool) {
        let count = self.items.len();
        let mut next = self.at;
        for _ in 0..count {
            next = (next + if back { count - 1 } else { 1 }) % count;
            if self.items[next].enabled {
                self.at = next;
                let lines = self.items[..=next].iter().filter(|item| item.apart).count();
                self.scroll.scroll_to_item(next + lines);
                return;
            }
        }
    }

    fn key(s: &mut Studio, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Studio>) {
        let Some(menu) = &mut s.menu else { return };
        match event.keystroke.key.as_str() {
            "down" => menu.step(false),
            "up" => menu.step(true),
            "home" => {
                menu.at = menu.items.len() - 1;
                menu.step(false);
            }
            "end" => {
                menu.at = 0;
                menu.step(true);
            }
            _ if is_activate_key(event) => Self::take(s, menu_at(s), w, cx),
            _ => return,
        }
        cx.stop_propagation();
        cx.notify();
    }

    fn take(s: &mut Studio, index: usize, w: &mut Window, cx: &mut Context<Studio>) {
        let Some(item) = s.menu.as_ref().and_then(|menu| menu.items.get(index)).cloned() else {
            return;
        };
        if item.enabled {
            Self::close(s, w, cx);
            s.execute(item.action, w, cx);
        }
    }

    pub(super) fn draw(&self, p: UiPalette, w: &Window, cx: &mut Context<Studio>) -> Stateful<Div> {
        let shortcuts = self.items.iter().any(|item| !item.shortcut.is_empty()) && w.viewport_size().width >= px(300.);
        let width = p
            .grow(if shortcuts { 268. } else { 200. })
            .min(w.viewport_size().width - px(2. * EDGE));
        let height = w.viewport_size().height - px(2. * EDGE);
        let mut list = div()
            .id("menu")
            .role(Role::Menu)
            .aria_label(self.name)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key))
            .occlude()
            .w(width)
            .max_h(height)
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(4.))
            .rounded(px(RADIUS + 2.))
            .bg(rgb(p.surface_elevated))
            .border_1()
            .border_color(rgb(p.line))
            .flex()
            .flex_col();
        for (index, item) in self.items.iter().enumerate() {
            let at = index == self.at;
            list = list
                .when(item.apart, |d| {
                    d.child(
                        div()
                            .h(px(9.))
                            .flex_none()
                            .flex()
                            .items_center()
                            .child(div().h(px(1.)).w_full().mx(px(8.)).bg(rgb(p.surface))),
                    )
                })
                .child(
                    div()
                        .id(("menu-item", index))
                        .role(Role::MenuItem)
                        .aria_label(item.label.clone())
                        .aria_disabled(!item.enabled)
                        .aria_selected(at)
                        .when_some(item.chosen, |d, chosen| {
                            d.aria_toggled(if chosen { Toggled::True } else { Toggled::False })
                        })
                        .when(!item.shortcut.is_empty(), |d| {
                            d.aria_keyshortcuts(item.shortcut.replace("Ctrl", "Control"))
                        })
                        .when(at, |d| d.aria_active_descendant().bg(rgba(p.selection_bg())))
                        .h(p.grow(ROW))
                        .flex_none()
                        .px(px(8.))
                        .rounded(px(RADIUS - 2.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .when(!item.enabled, |d| d.opacity(0.5))
                        .when(item.enabled, |d| {
                            d.cursor_pointer()
                                .on_mouse_move(cx.listener(move |s, _, _, cx| {
                                    if let Some(menu) = &mut s.menu
                                        && menu.at != index
                                    {
                                        menu.at = index;
                                        cx.notify();
                                    }
                                }))
                                .on_click(cx.listener(move |s, _, w, cx| Self::take(s, index, w, cx)))
                        })
                        .child(p.icon(item.icon, p.muted, 16.).flex_none())
                        .child(div().flex_1().min_w_0().truncate().child(item.label.clone()))
                        .when(shortcuts && !item.shortcut.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .text_size(p.interface.px(11.))
                                    .text_color(rgb(p.muted))
                                    .child(item.shortcut),
                            )
                        }),
                );
        }
        list
    }
}

fn menu_at(s: &Studio) -> usize {
    s.menu.as_ref().map_or(0, |menu| menu.at)
}

pub(super) fn anchored(
    s: &mut Studio,
    opener: &Key,
    right: bool,
    w: &Window,
    cx: &mut Context<Studio>,
) -> Option<Deferred> {
    let menu = s.menu.as_mut().filter(|menu| menu.opener == *opener)?;
    menu.drawn = true;
    let panel = menu.draw(s.palette, w, cx);
    let corner = if right { Anchor::TopRight } else { Anchor::TopLeft };
    Some(
        deferred(
            gpui::anchored()
                .anchor(corner)
                .snap_to_window_with_margin(px(EDGE))
                .child(div().occlude().pt(px(4.)).child(panel)),
        )
        .with_priority(2),
    )
}

fn backdrop(cx: &mut Context<Studio>) -> Deferred {
    deferred(
        div()
            .id("menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|s, _, w, cx| Menu::close(s, w, cx)))
            .on_mouse_down(MouseButton::Right, cx.listener(|s, _, w, cx| Menu::close(s, w, cx))),
    )
    .with_priority(1)
}
