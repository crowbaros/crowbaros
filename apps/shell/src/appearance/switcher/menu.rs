// SPDX-License-Identifier: MIT

use super::{Browser, Filter, SwitcherControl as Control, ThemeSwitcher};
use crowbar_ui::{FocusPool, UiPalette, bind_activate};
use gpui::{prelude::*, *};

pub(super) struct Item {
    pub(super) control: Control,
    title: &'static str,
    shortcut: &'static str,
}

pub(super) fn items(browser: &Browser) -> Vec<Item> {
    let favorite = browser.index().and_then(|i| browser.hint(i)).and_then(|h| h.favorite);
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
        title: if browser.defaults {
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

pub(super) fn render(
    browser: &Browser,
    controls: &mut FocusPool<Control>,
    width: f32,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<ThemeSwitcher>,
) -> (Div, bool) {
    let mut has_focus = false;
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
    for (i, item) in items(browser).into_iter().enumerate() {
        if i == 3 {
            menu = menu.child(div().h(px(6.)));
        }
        let control = item.control;
        let handle = controls.handle(control.clone(), cx);
        let focused = handle.is_focused(w);
        has_focus |= focused;
        let selected = matches!(control, Control::Filter(filter) if browser.filter == filter);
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
            .when(focused, |el| el.border_color(rgb(crowbar_ui::compact::signal(p))))
            .hover(move |el| el.bg(rgb(p.surface_elevated)))
            .child(
                div()
                    .w(px(14.))
                    .text_color(rgb(crowbar_ui::compact::signal(p)))
                    .child(if selected { "✓" } else { "" }),
            )
            .child(div().flex_1().child(item.title))
            .child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(item.shortcut));
        let view = cx.weak_entity();
        menu = menu.child(bind_activate(option, true, move |w, cx| {
            let _ = view.update(cx, |this, cx| this.activate(control.clone(), w, cx));
        }));
    }
    let layer = div()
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
        .child(div().flex().justify_end().pr_4().w(px(width)).child(menu));
    (layer, has_focus)
}
