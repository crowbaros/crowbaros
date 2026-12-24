// SPDX-License-Identifier: MIT

use super::{Filter, SwitcherControl as Control, ThemeSwitcher, browse::TONES};
use crowbar_theme::Appearance;
use crowbar_ui::{UiPalette, bind_activate, compact::signal};
use gpui::{prelude::*, *};

const ROW: f32 = 36.;

pub(super) struct Item {
    pub(super) control: Control,
    title: &'static str,
    shortcut: &'static str,
}

pub(super) fn items(view: &ThemeSwitcher, w: &Window, cx: &App) -> Vec<Item> {
    let favorite = view.favorite_target(w, cx).and_then(|h| h.favorite);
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
    if !view.tones_shown(w, cx) {
        items.extend(TONES.map(|tone| Item {
            control: Control::Tone(tone),
            title: tone.map_or("All tones", Appearance::label),
            shortcut: "",
        }));
    }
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
    if view.compact(w, cx) && view.customize_target(cx).is_some() {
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
    let compact = view.compact(w, cx);
    let grouped = compact && height < f32::from(p.grow(240.));
    let short = height < f32::from(p.grow(164.));
    let mut has_focus = view.menu_focus.is_focused(w);
    let menu = div()
        .id("theme-actions")
        .role(Role::Group)
        .aria_label("Theme options")
        .occlude()
        .track_focus(&view.menu_focus)
        .w(px(width.min(p.grow(if grouped { 308. } else { 260. }).into())))
        .max_h(px((height - 12.).max(36.)))
        .p(px(if short { 3. } else { 8. }))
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
    let commands = items(view, w, cx);
    let rows = commands.chunk_by(|a, b| {
        matches!((&a.control, &b.control), (Control::Tone(_), Control::Tone(_)))
            || grouped
                && matches!(
                    (&a.control, &b.control),
                    (Control::Filter(_), Control::Filter(_)) | (Control::Customize, Control::CreateTheme)
                )
    });
    let mut lines = 0.;
    let mut group = 0;
    for (i, items) in rows.enumerate() {
        lines += 1.;
        let next = match items[0].control {
            Control::Filter(_) => 0,
            Control::Tone(_) => 1,
            _ => 2,
        };
        let apart = std::mem::replace(&mut group, next) != next && !compact;
        let mut row = div().flex().flex_none().when(apart, |el| el.mt(px(6.)));
        for item in items {
            let control = item.control.clone();
            let handle = view.controls.handle(control.clone(), cx);
            let focused = handle.is_focused(w);
            if focused {
                has_focus = true;
                view.menu_scroll.scroll_to_item(i);
            }
            let choice = match control {
                Control::Filter(filter) => Some(view.browser.filter == filter),
                Control::Tone(tone) => Some(view.browser.tone == tone),
                _ => None,
            };
            let selected = choice == Some(true);
            let beside = grouped || matches!(control, Control::Tone(_));
            let target = match control {
                Control::Favorite if compact => view.browser.index(),
                Control::Customize => view.customize_target(cx),
                _ => None,
            }
            .map(|i| view.browser.themes[i].name.as_str());
            let title: SharedString = match target {
                Some(name) => format!("{} · {name}", item.title).into(),
                None => item.title.into(),
            };
            let option = div()
                .id(SharedString::from(format!("theme-option-{control:?}")))
                .role(Role::Button)
                .aria_label(title.clone())
                .track_focus(&handle)
                .flex()
                .items_center()
                .flex_1()
                .min_w_0()
                .rounded(px(7.))
                .cursor_pointer()
                .border_2()
                .border_color(transparent_black())
                .when_some(choice, |el, chosen| el.aria_toggled(chosen.into()))
                .when(focused, |el| el.border_color(rgb(signal(p))))
                .hover(move |el| el.bg(rgb(p.surface_elevated)));
            let option = if beside {
                let title = match (&control, target) {
                    (Control::Filter(Filter::All), _) => "All".into(),
                    (Control::Customize, Some(name)) => format!("Edit {name}").into(),
                    _ => title,
                };
                option
                    .h(p.grow(if short { 23. } else { 28. }))
                    .text_size(p.interface.px(if short { 11.5 } else { 12.5 }))
                    .justify_center()
                    .when(selected, |el| {
                        el.bg(rgba((signal(p) << 8) | 0x1c))
                            .text_color(rgb(signal(p)))
                            .font_weight(FontWeight::SEMIBOLD)
                    })
                    .child(div().min_w_0().truncate().child(title))
            } else {
                option
                    .gap(px(8.))
                    .px(px(8.))
                    .h(p.grow(if compact { 27. } else { ROW }))
                    .text_size(p.interface.px(13.))
                    .child(div().w(px(14.)).flex().items_center().when(selected, |mark| {
                        mark.child(p.icon(crowbar_ui::Icon::Check, signal(p), 14.))
                    }))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .when(width >= f32::from(p.grow(260.)), |el| {
                        el.child(
                            div()
                                .text_size(p.interface.px(12.))
                                .text_color(rgb(p.muted))
                                .child(item.shortcut),
                        )
                    })
            };
            let weak = cx.weak_entity();
            row = row.child(bind_activate(option, true, move |w, cx| {
                let _ = weak.update(cx, |this, cx| this.activate(control.clone(), w, cx));
            }));
        }
        list = list.child(row);
    }
    let layer = div()
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .items_end()
        .justify_center()
        .pb(px(if compact {
            6.
        } else {
            (height - 76. - lines * f32::from(p.grow(ROW))).clamp(8., 292.)
        }))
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
                .when(compact, gpui::Styled::justify_center)
                .w(px(width))
                .child(menu.child(list)),
        );
    (layer, has_focus)
}
