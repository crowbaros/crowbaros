// SPDX-License-Identifier: MIT
use crowbar_ui::Icon;
use gpui::{prelude::*, *};

use super::{Action, Card, Drag, Pins, layout, natural};
use crate::theme::Palette;

fn at(bounds: Bounds<Pixels>) -> Div {
    div()
        .absolute()
        .left(bounds.left())
        .top(bounds.top())
        .w(bounds.size.width)
        .h(bounds.size.height)
}

impl Pins {
    fn key(&mut self, event: &KeyDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(id) = self.focused else { return };
        if event.is_held || (self.drag.is_some() && event.keystroke.key != "escape") {
            return;
        }
        let mods = event.keystroke.modifiers;
        let action = match event.keystroke.key.as_str() {
            "enter" if !mods.modified() => Action::Edit,
            "c" if mods == Modifiers::control() => Action::Copy,
            "s" if mods == Modifiers::control() => Action::Save,
            "a" if mods == Modifiers::control_shift() => Action::Ask,
            "escape" if !mods.modified() => Action::Close,
            _ => return,
        };
        self.perform(id, action, w, cx);
    }

    fn hit(&self, at: Point<Pixels>) -> Option<usize> {
        self.cards
            .iter()
            .rev()
            .find(|card| card.bounds().contains(&at))
            .map(|card| card.id)
    }

    fn press(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).snapshot.locked || !w.is_layer_mapped() {
            return;
        }
        let position = event.position;
        let Some(index) = self.hit(position).and_then(|id| self.index(id)) else {
            return;
        };
        let id = self.cards[index].id;
        if event.button == MouseButton::Middle {
            return self.remove(id, w, cx);
        }
        self.focus_card(id, w, cx);
        if event.button != MouseButton::Left {
            return;
        }
        self.hover = Some(id);
        let mut card = self.cards.remove(index);
        if event.click_count == 2 {
            card.placement
                .zoom_at(position, 1., natural(&card.saved), w.viewport_size());
        } else {
            self.drag = Some(Drag {
                id,
                offset: position - card.placement.origin,
            });
        }
        self.cards.push(card);
        cx.notify();
    }

    fn motion(&mut self, at: Point<Pixels>, release: bool, w: &Window, cx: &mut Context<Self>) {
        if self.model.read(cx).snapshot.locked || !w.is_layer_mapped() {
            return;
        }
        let display = w.viewport_size();
        if let Some(drag) = &self.drag
            && let Some(index) = self.index(drag.id)
        {
            let card = &mut self.cards[index];
            card.placement.origin = at - drag.offset;
            card.placement.keep_visible(natural(&card.saved), display);
            if release {
                self.drag = None;
                self.hover = self.hit(at);
            }
            cx.notify();
        } else if !self
            .toolbar(display, self.palette(w, cx).text_size())
            .is_some_and(|(_, bar)| bar.contains(&at))
        {
            let hover = self.hit(at);
            if hover != self.hover {
                self.hover = hover;
                cx.notify();
            }
        }
    }

    fn wheel(&mut self, event: &ScrollEvent, w: &mut Window, cx: &mut Context<Self>) {
        if self.model.read(cx).snapshot.locked || !w.is_layer_mapped() || self.drag.is_some() {
            return;
        }
        let Some(index) = self.hit(event.position).and_then(|id| self.index(id)) else {
            return;
        };
        let steps = event.delta.pixel_delta(px(24.)).y / px(24.);
        if !steps.is_finite() || steps == 0. {
            return;
        }
        let card = &mut self.cards[index];
        let zoom = card.placement.zoom * 1.12_f32.powf(steps);
        card.placement
            .zoom_at(event.position, zoom, natural(&card.saved), w.viewport_size());
        self.hover = Some(card.id);
        cx.notify();
    }

    fn controls(&self, card: &Card, bar: Bounds<Pixels>, p: Palette, cx: &mut Context<Self>) -> Stateful<Div> {
        let id = card.id;
        let saved = card.saved.name.is_some();
        at(bar)
            .id(("pin-controls", id))
            .role(Role::Group)
            .aria_label("Pinned screenshot controls")
            .flex()
            .items_center()
            .gap(px(layout::CONTROL_GAP))
            .p(px(layout::CONTROLS_INSET))
            .rounded(px(9.))
            .bg(rgb(p.canvas))
            .border_1()
            .border_color(rgb(p.line))
            .cursor_default()
            .shadow_md()
            .on_any_mouse_down(cx.listener(move |pins, event: &MouseDownEvent, w, cx| {
                cx.stop_propagation();
                if event.button == MouseButton::Middle {
                    pins.perform(id, Action::Close, w, cx);
                } else if pins.hover == Some(id) && !pins.model.read(cx).snapshot.locked && w.is_layer_mapped() {
                    pins.focus_card(id, w, cx);
                }
            }))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .children(
                [
                    ("Edit", Action::Edit, "Enter"),
                    ("Copy", Action::Copy, "Control+C"),
                    ("Save", Action::Save, "Control+S"),
                    ("Ask", Action::Ask, "Control+Shift+A"),
                    ("Close", Action::Close, "Escape"),
                ]
                .map(|(label, action, shortcut)| {
                    let disabled =
                        (card.work.is_some() && action != Action::Close) || (saved && action == Action::Save);
                    div()
                        .id((label, id))
                        .debug_selector(|| label.to_owned())
                        .role(Role::Button)
                        .aria_label(label)
                        .aria_keyshortcuts(shortcut)
                        .aria_disabled(disabled)
                        .flex_1()
                        .min_w_0()
                        .h(p.grow(layout::CONTROL))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(5.))
                        .when(action == Action::Close, |d| {
                            d.flex_none()
                                .w(px(layout::CONTROL))
                                .child(p.icon(Icon::Close, p.text, 14.))
                        })
                        .when(action == Action::Save && saved, |d| {
                            d.child(p.icon(Icon::Check, p.text, 15.))
                                .aria_description("Already saved")
                        })
                        .when(action != Action::Close && !(action == Action::Save && saved), |d| {
                            d.child(div().min_w_0().truncate().child(label))
                        })
                        .when(disabled, |d| d.opacity(0.6))
                        .when(!disabled, |d| {
                            d.cursor_pointer()
                                .hover(move |d| d.bg(rgb(p.surface_elevated)))
                                .active(move |d| d.bg(rgb(p.surface)))
                                .on_click(cx.listener(move |pins, event: &ClickEvent, w, cx| {
                                    if event.click_count() == 1 && pins.hover == Some(id) {
                                        pins.perform(id, action, w, cx);
                                    }
                                }))
                        })
                }),
            )
    }
}

impl Render for Pins {
    fn render(&mut self, w: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let model = self.model.read(cx);
        let display = w.viewport_size();
        let root = div().relative().size_full().overflow_hidden();
        if model.snapshot.locked || !w.is_layer_mapped() || display.width <= px(1.) || display.height <= px(1.) {
            return root.into_any_element();
        }
        let p = self.palette(w, cx);
        let text = p.text_size();
        for card in &mut self.cards {
            card.placement.keep_visible(natural(&card.saved), display);
        }
        self.update_input(w, text);
        root.id("screenshot-pins")
            .track_focus(&self.focus)
            .font(p.interface.font())
            .text_size(p.interface.px(12.))
            .text_color(rgb(p.text))
            .on_key_down(cx.listener(Self::key))
            .on_any_mouse_down(cx.listener(Self::press))
            .on_mouse_move(cx.listener(|pins, e: &MouseMoveEvent, w, cx| {
                if e.pressed_button != Some(MouseButton::Left) && pins.drag.take().is_some() {
                    cx.notify();
                }
                pins.motion(e.position, false, w, cx);
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|pins, e: &MouseUpEvent, w, cx| pins.motion(e.position, true, w, cx)),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|pins, e: &MouseUpEvent, w, cx| pins.motion(e.position, true, w, cx)),
            )
            .on_scroll(cx.listener(Self::wheel))
            .on_hover(cx.listener(|pins, hovered: &bool, _, cx| {
                if !hovered && pins.hover.take().is_some() {
                    cx.notify();
                }
            }))
            .children(self.cards.iter().map(|card| {
                let id = card.id;
                let focused = self.focused == Some(id) && w.is_window_active();
                at(card.bounds())
                    .id(("screenshot-pin", id))
                    .debug_selector(move || format!("Pinned screenshot {id}"))
                    .role(Role::Image)
                    .aria_label(format!("Pinned screenshot {id}"))
                    .aria_description("Drag to move. Scroll to zoom. Double-click to reset. Enter to edit. Ctrl+C to copy. Ctrl+S to save. Ctrl+Shift+A to ask. Middle-click or Escape to close.")
                    .cursor(if self.drag.is_some() {
                        CursorStyle::ClosedHand
                    } else {
                        CursorStyle::OpenHand
                    })
                    .map(|el| {
                        if focused {
                            crowbar_ui::compact::focus_ring(el, p.ui)
                        } else {
                            el.shadow(vec![
                                BoxShadow::new(px(0.), px(0.), rgb(p.line).into()).spread_radius(px(1.)),
                            ])
                        }
                    })
                    .child(img(card.image.clone()).size_full().object_fit(ObjectFit::Fill)
                        .when(focused, |image| image.debug_selector(|| "Focused pin".into())))
            }))
            .children(self.cards.iter().filter_map(|card| {
                let message = card.message?;
                let bar = layout::controls(card.bounds(), display, text);
                let status = p.grow(24.);
                let y = if self.hover != Some(card.id) || self.drag.is_some() {
                    bar.top()
                } else if bar.bottom() + status <= display.height {
                    bar.bottom()
                } else {
                    bar.top() - status
                };
                Some(
                    div()
                        .absolute()
                        .left(bar.left())
                        .top(y)
                        .id(("pin-status", card.id))
                        .role(Role::Status)
                        .aria_label(message)
                        .px(px(8.))
                        .py(px(3.))
                        .rounded(px(5.))
                        .bg(rgb(p.canvas))
                        .child(message),
                )
            }))
            .when_some(self.toolbar(display, text), |root, (card, bar)| {
                root.child(self.controls(card, bar, p, cx))
            })
            .into_any_element()
    }
}
