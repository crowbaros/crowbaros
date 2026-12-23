// SPDX-License-Identifier: MIT

use super::{Choice, EditMenu, MenuHost};
use crate::UiPalette;
use gpui::{prelude::*, *};
use std::rc::Rc;

const EDGE: f32 = 6.;
const ROW: f32 = 28.;
const PAD: f32 = 5.;

fn placement(anchor: Point<Pixels>, viewport: Size<Pixels>, rows: usize, p: UiPalette) -> Bounds<Pixels> {
    let edge = px(EDGE);
    let width = p.grow(214.).min((viewport.width - edge * 2.).max(px(1.)));
    let height = (px(2. * (PAD + 1.)) + p.grow(ROW) * rows as f32).min((viewport.height - edge * 2.).max(px(1.)));
    let left = anchor.x.clamp(edge, (viewport.width - width - edge).max(edge));
    let bottom = (viewport.height - height - edge).max(edge);
    let top = if anchor.y <= bottom {
        anchor.y.max(edge)
    } else {
        (anchor.y - height).clamp(edge, bottom)
    };
    Bounds::new(point(left, top), size(width, height))
}

fn label<'a>(menu: &'a EditMenu, choice: &'a Choice) -> (&'a str, &'static str) {
    match choice {
        Choice::Replace(text) => (text, ""),
        Choice::Ignore => ("Ignore", ""),
        Choice::Add => ("Add to Dictionary", ""),
        Choice::Remove => ("Remove from Dictionary", ""),
        Choice::Cut => ("Cut", "Ctrl+X"),
        Choice::Copy => ("Copy", "Ctrl+C"),
        Choice::Paste => ("Paste", "Ctrl+V"),
        Choice::SelectAll => ("Select All", "Ctrl+A"),
        Choice::Command(index) => (menu.commands[*index].label, menu.commands[*index].shortcut),
    }
}

pub(super) fn render<T: MenuHost>(menu: &EditMenu, owner: &Entity<T>, p: UiPalette, window: &Window) -> Deferred {
    let bounds = placement(
        menu.anchor,
        window.viewport_size(),
        menu.items.len() + usize::from(menu.failed),
        p,
    );
    let dismiss = || {
        let owner = owner.clone();
        let identity = menu.identity.clone();
        move |_: &MouseDownEvent, _: &mut Window, cx: &mut App| {
            cx.stop_propagation();
            owner.update(cx, |host, cx| {
                if host.edit_menu().is_some_and(|m| Rc::ptr_eq(&m.identity, &identity)) {
                    host.dismiss_edit_menu();
                    cx.notify();
                }
            });
        }
    };
    let panel = div()
        .id("writing-menu")
        .role(Role::Menu)
        .aria_label(menu.name)
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
        .p(px(PAD))
        .rounded(px(10.))
        .bg(rgb(p.surface_elevated))
        .border_1()
        .border_color(rgb(p.line))
        .shadow_md()
        .flex()
        .flex_col()
        .overflow_y_scroll()
        .track_scroll(&menu.scroll)
        .on_mouse_down(MouseButton::Left, |_, w, cx| {
            w.prevent_default();
            cx.stop_propagation();
        })
        .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
        .children(menu.items.iter().enumerate().map(|(index, item)| {
            let (text, shortcut) = label(menu, &item.choice);
            let active = menu.selected == Some(index);
            let enabled = item.enabled && !menu.saving;
            let action = item.choice.clone();
            let id = menu.identity.clone();
            let target = owner.clone();
            div()
                .id(("writing-choice", index))
                .role(Role::MenuItem)
                .aria_label(text.to_owned())
                .aria_disabled(!enabled)
                .aria_selected(active)
                .when(!shortcut.is_empty(), |d| {
                    d.aria_keyshortcuts(shortcut.replace("Ctrl+", "Control+"))
                })
                .h(p.grow(ROW))
                .w_full()
                .flex_none()
                .px(px(7.))
                .rounded(px(5.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(4.))
                .text_size(p.interface.px(13.))
                .text_color(rgb(p.text))
                .when(active, |d| {
                    d.aria_active_descendant()
                        .bg(rgb(p.accent))
                        .text_color(rgb(p.on_accent))
                })
                .when(!enabled, |d| d.opacity(0.55))
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(move |s| s.bg(rgb(p.accent)).text_color(rgb(p.on_accent)))
                        .on_click(move |_, window, cx| {
                            cx.stop_propagation();
                            target.update(cx, |host, cx| {
                                if host.edit_menu().is_some_and(|m| Rc::ptr_eq(&m.identity, &id)) {
                                    EditMenu::pick(host, action.clone(), window, cx);
                                }
                            });
                        })
                })
                .child(div().min_w_0().truncate().child(text.to_owned()))
                .when(!shortcut.is_empty() && bounds.size.width > p.grow(160.), |d| {
                    d.child(div().flex_none().text_size(p.interface.px(11.)).child(shortcut))
                })
        }))
        .when(menu.failed, |d| {
            d.child(
                div()
                    .id("spelling-save-failed")
                    .role(Role::Status)
                    .aria_label("Could not save the word.")
                    .px(px(7.))
                    .h(p.grow(ROW))
                    .flex_none()
                    .truncate()
                    .text_size(p.interface.px(12.))
                    .text_color(rgb(p.text))
                    .child("Could not save the word."),
            )
        });
    deferred(
        div()
            .id("writing-menu-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, dismiss())
            .on_mouse_down(MouseButton::Right, dismiss())
            .child(panel),
    )
    .with_priority(4)
}

#[cfg(test)]
mod tests {
    use super::{EDGE, PAD, ROW, placement};
    use crate::UiPalette;
    use crowbar_theme::typography::TextSize;
    use gpui::{point, px, size};

    #[test]
    fn spelling_menu_checks_clipboard_offers_without_reading_their_contents() {
        let fallback = || panic!("requested clipboard data");
        for mime in ["text/plain;charset=utf-8", "UTF8_STRING"] {
            assert!(super::super::text_offered(
                Some(vec!["image/png".into(), mime.into()]),
                fallback
            ));
        }
        assert!(!super::super::text_offered(Some(vec!["text/plain".into()]), fallback));
        assert!(!super::super::text_offered(Some(vec!["image/png".into()]), fallback));
        assert!(!super::super::text_offered(Some(vec![]), fallback));
        assert!(super::super::text_offered(None, || true));
    }

    #[test]
    fn the_longest_menu_fits_even_at_a_corner_of_a_narrow_window_at_every_text_size() {
        for text in [11, 13, 20] {
            let p = UiPalette::default().with_text_size(TextSize::new(text).unwrap());
            for (width, height) in [(400., 300.), (213., 133.), (165., 90.)] {
                let viewport = size(px(width), px(height));
                let anchor = point(px(width - 10.), px(height - 10.));
                let panel = placement(anchor, viewport, 12, p);
                assert!(panel.left() >= px(EDGE) && panel.top() >= px(EDGE));
                assert!(panel.right() <= viewport.width - px(EDGE));
                assert!(panel.bottom() <= viewport.height - px(EDGE));
            }
            let anchor = point(px(20.), px(40.));
            let roomy = placement(anchor, size(px(800.), px(600.)), 4, p);
            assert_eq!(roomy.origin, anchor);
            assert_eq!(roomy.size.width, px(p.text_size().grow(214.)));
            assert_eq!(roomy.size.height, px(2. * (PAD + 1.) + 4. * p.text_size().grow(ROW)));
        }
    }
}
