// SPDX-License-Identifier: MIT

use super::{Filter, SwitcherControl as Control, ThemeSwitcher};
use crate::model::Popover;
use crowbar_ui::bind_activate;
use gpui::{prelude::*, *};

struct Item {
    control: Control,
    title: &'static str,
    shortcut: &'static str,
}

impl ThemeSwitcher {
    fn menu_items(&self) -> Vec<Item> {
        let favorite = self
            .browser
            .index()
            .and_then(|i| self.browser.hint(i))
            .and_then(|h| h.favorite);
        let mut items = vec![
            Item {
                control: Control::Filter(Filter::All),
                title: "All themes",
                shortcut: "Ctrl 1",
            },
            Item {
                control: Control::Filter(Filter::Favorites),
                title: "Favorites",
                shortcut: "Ctrl 2",
            },
            Item {
                control: Control::Filter(Filter::Recent),
                title: "Recent",
                shortcut: "Ctrl 3",
            },
        ];
        if let Some(marked) = favorite {
            items.push(Item {
                control: Control::Favorite,
                title: if marked {
                    "Remove from favorites"
                } else {
                    "Add to favorites"
                },
                shortcut: "Ctrl D",
            });
        }
        items.push(Item {
            control: Control::Defaults,
            title: if self.browser.defaults {
                "Show my choices"
            } else {
                "See theme defaults"
            },
            shortcut: "",
        });
        items.push(Item {
            control: Control::CreateTheme,
            title: "Create theme…",
            shortcut: "",
        });
        items
    }

    pub(super) fn open_menu(&mut self, first: Control, w: &mut Window, cx: &mut Context<Self>) {
        self.menu_open = true;
        w.focus(&self.controls.handle(first, cx), cx);
        cx.notify();
    }

    pub(super) fn close_menu(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.menu_open = false;
            w.focus(&self.controls.handle(Control::More, cx), cx);
            cx.notify();
        }
    }

    pub(super) fn escape(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if self.menu_open {
            self.close_menu(w, cx);
        } else {
            self.close(w, cx);
        }
    }

    pub(super) fn menu_key(&mut self, key: &str, shift: bool, w: &mut Window, cx: &mut Context<Self>) {
        let items = self.menu_items();
        let index = items
            .iter()
            .position(|item| self.controls.get(&item.control).is_some_and(|h| h.is_focused(w)))
            .unwrap_or(0);
        let last = items.len() - 1;
        let next = match key {
            "escape" | "tab" => {
                self.close_menu(w, cx);
                if shift && key == "tab" {
                    w.focus(&self.input.focus_handle(cx), cx);
                }
                return;
            }
            "down" => (index + 1) % items.len(),
            "up" => index.checked_sub(1).unwrap_or(last),
            "home" => 0,
            "end" => last,
            _ => return,
        };
        w.focus(&self.controls.handle(items[next].control.clone(), cx), cx);
        cx.notify();
    }

    pub(super) fn menu(&mut self, width: f32, w: &Window, cx: &mut Context<Self>) -> Div {
        let p = self.model.read(cx).palette();
        let mut menu = div()
            .id("theme-actions")
            .role(Role::Group)
            .aria_label("Theme options")
            .occlude()
            .w(px(260.))
            .p_2()
            .border_1()
            .border_color(rgb(p.line))
            .rounded(px(12.))
            .bg(rgb(p.surface))
            .flex()
            .flex_col()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
        for (i, item) in self.menu_items().into_iter().enumerate() {
            if i == 3 {
                menu = menu.child(div().mx_2().my_1().h(px(1.)).bg(rgb(p.line)));
            }
            let control = item.control;
            let handle = self.controls.handle(control.clone(), cx);
            let focused = handle.is_focused(w);
            self.focus_visible |= focused;
            let selected = matches!(control, Control::Filter(filter) if self.browser.filter == filter);
            let option = div()
                .id(("theme-option", i))
                .role(Role::Button)
                .aria_label(item.title)
                .track_focus(&handle)
                .flex()
                .items_center()
                .gap_2()
                .px_2()
                .rounded(px(7.))
                .h(px(36.))
                .cursor_pointer()
                .border_2()
                .border_color(transparent_black())
                .when(focused, |el| el.border_color(rgb(p.focus)).border_dashed())
                .hover(move |el| el.bg(rgb(p.surface_elevated)))
                .child(
                    div()
                        .w(px(14.))
                        .text_color(rgb(p.focus))
                        .child(if selected { "✓" } else { "" }),
                )
                .child(div().flex_1().child(item.title))
                .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(item.shortcut));
            let view = cx.weak_entity();
            menu = menu.child(bind_activate(option, true, move |w, cx| {
                let _ = view.update(cx, |this, cx| this.activate(control.clone(), w, cx));
            }));
        }
        div()
            .absolute()
            .inset_0()
            .occlude()
            .flex()
            .items_end()
            .justify_center()
            .pb(px((f32::from(w.viewport_size().height) - 256.).clamp(8., 292.)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, w, cx| {
                    cx.stop_propagation();
                    this.close_menu(w, cx);
                }),
            )
            .child(div().flex().justify_end().pr_4().w(px(width)).child(menu))
    }
}
