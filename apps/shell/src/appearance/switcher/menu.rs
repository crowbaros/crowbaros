// SPDX-License-Identifier: MIT

use super::{Filter, SwitcherControl as Control, ThemeSwitcher};
use crowbar_ui::{UiPalette, bind_activate};
use gpui::{prelude::*, *};

pub(super) struct Item {
    pub(super) control: Control,
    title: &'static str,
    shortcut: &'static str,
}

pub(super) fn items(view: &ThemeSwitcher, w: &Window, cx: &App) -> Vec<Item> {
    let browser = &view.browser;
    let favorite = browser.index().and_then(|i| browser.hint(i)).and_then(|h| h.favorite);
    let mut items = vec![
        Item {
            control: Control::Filter(Filter::All),
            title: "All themes",
            shortcut: "Ctrl+1",
        },
        Item {
            control: Control::Filter(Filter::Favorites),
            title: "Favorites",
            shortcut: "Ctrl+2",
        },
        Item {
            control: Control::Filter(Filter::Recent),
            title: "Recent",
            shortcut: "Ctrl+3",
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
            shortcut: "Ctrl+D",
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
    if super::compact(w) && (view.live.is_none() && view.pending.is_none() || view.displayed(cx).is_some()) {
        items.push(Item {
            control: Control::Customize,
            title: "Customize",
            shortcut: "Ctrl+E",
        });
    }
    items.push(Item {
        control: Control::CreateTheme,
        title: "Create theme…",
        shortcut: "",
    });
    items
}

pub(super) fn render(
    view: &mut ThemeSwitcher,
    width: f32,
    p: UiPalette,
    w: &Window,
    cx: &mut Context<ThemeSwitcher>,
) -> (Div, bool) {
    let height = f32::from(w.viewport_size().height);
    let compact = super::compact(w);
    let narrow = width < 260.;
    let mut has_focus = view.menu_focus.is_focused(w);
    let menu = div()
        .id("theme-actions")
        .role(Role::Group)
        .aria_label("Theme options")
        .occlude()
        .track_focus(&view.menu_focus)
        .w(px(width.min(260.)))
        .max_h(px((height - 12.).max(36.)))
        .p(px(if compact { 5. } else { 8. }))
        .border_1()
        .border_color(rgb(p.line))
        .rounded(px(12.))
        .bg(rgb(p.surface))
        .flex()
        .flex_col()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation());
    let mut list = div()
        .id("theme-option-list")
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .track_scroll(&view.menu_scroll)
        .on_scroll(cx.listener(|this, _: &ScrollEvent, w, cx| {
            if this.menu_scroll.max_offset().y > px(0.) {
                w.focus(&this.menu_focus, cx);
                cx.notify();
            }
            cx.stop_propagation();
        }));
    for (i, item) in items(view, w, cx).into_iter().enumerate() {
        let control = item.control;
        let handle = view.controls.handle(control.clone(), cx);
        let focused = handle.is_focused(w);
        if focused {
            has_focus = true;
            view.menu_scroll.scroll_to_item(i);
        }
        let selected = matches!(control, Control::Filter(filter) if view.browser.filter == filter);
        let option = div()
            .id(SharedString::from(format!("theme-option-{control:?}")))
            .role(Role::Button)
            .aria_label(item.title)
            .track_focus(&handle)
            .flex()
            .items_center()
            .flex_none()
            .when(i == 3 && !compact, |el| el.mt(px(6.)))
            .gap(px(if compact { 4. } else { 8. }))
            .px(px(if compact { 4. } else { 8. }))
            .rounded(px(7.))
            .h(px(if compact { 27. } else { 36. }))
            .text_size(px(if compact { 12. } else { 13. }))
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
            .child(div().flex_1().min_w_0().truncate().child(item.title))
            .when(!narrow, |el| {
                el.child(div().text_size(px(12.)).text_color(rgb(p.muted)).child(item.shortcut))
            });
        let weak = cx.weak_entity();
        list = list.child(bind_activate(option, true, move |w, cx| {
            let _ = weak.update(cx, |this, cx| this.activate(control.clone(), w, cx));
        }));
    }
    let layer = div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_end()
        .justify_center()
        .pb(px(if compact { 6. } else { (height - 256.).clamp(8., 292.) }))
        .on_mouse_down(
            MouseButton::Left,
            cx.listener(|this, _, w, cx| {
                cx.stop_propagation();
                this.close_menu(w, cx);
            }),
        )
        .child(
            div()
                .flex()
                .justify_end()
                .when(!compact, gpui::Styled::pr_4)
                .w(px(width))
                .child(menu.child(list)),
        );
    (layer, has_focus)
}
