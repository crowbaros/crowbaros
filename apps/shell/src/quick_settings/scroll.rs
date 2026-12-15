// SPDX-License-Identifier: MIT

use super::QuickSettingsPopover;
use crate::theme::Palette;
use gpui::{prelude::*, *};

#[derive(Clone, Copy, PartialEq)]
struct Thumb {
    visible: Pixels,
    hidden: Pixels,
    offset: Pixels,
}

impl Thumb {
    fn read(scroll: &ScrollHandle) -> Option<Self> {
        let visible = scroll.bounds().size.height;
        let hidden = scroll.max_offset().y;
        if hidden <= px(0.) || visible <= px(16.) {
            return None;
        }
        let thumb = Self {
            visible,
            hidden,
            offset: (-scroll.offset().y).clamp(px(0.), hidden),
        };
        (thumb.travel() > px(0.)).then_some(thumb)
    }

    fn height(self) -> Pixels {
        (self.visible * (self.visible / (self.visible + self.hidden))).max(px(16.))
    }

    fn travel(self) -> Pixels {
        self.visible - self.height()
    }

    fn top(self) -> Pixels {
        self.travel() * (self.offset / self.hidden)
    }
}

#[derive(Default)]
pub(super) struct ControlList {
    pub(super) handle: ScrollHandle,
    pub(super) scrolled: bool,
    thumb: Option<Thumb>,
    grip: Option<Pixels>,
}

impl ControlList {
    pub(super) fn dragging(&self) -> bool {
        self.grip.is_some()
    }

    pub(super) fn release(&mut self) -> bool {
        self.grip.take().is_some()
    }

    fn press(&mut self, y: Pixels) {
        let Some(thumb) = Thumb::read(&self.handle) else { return };
        let distance = y - self.handle.bounds().top() - thumb.top();
        if (px(0.)..=thumb.height()).contains(&distance) {
            self.grip = Some(distance);
        } else {
            let page = if distance < px(0.) {
                -thumb.visible
            } else {
                thumb.visible
            };
            let offset = (thumb.offset + page).clamp(px(0.), thumb.hidden);
            self.handle.set_offset(point(px(0.), -offset));
        }
    }

    pub(super) fn drag(&mut self, event: &MouseMoveEvent) {
        if let Some(grab) = self.grip
            && let Some(thumb) = Thumb::read(&self.handle)
            && event.pressed_button == Some(MouseButton::Left)
        {
            let top = event.position.y - self.handle.bounds().top() - grab;
            self.handle
                .set_offset(point(px(0.), -thumb.hidden * (top / thumb.travel()).clamp(0., 1.)));
        } else {
            self.grip = None;
        }
    }

    pub(super) fn area(&self, content: Stateful<Div>, p: Palette, cx: &Context<QuickSettingsPopover>) -> Div {
        let scroll = self.handle.clone();
        let last = self.thumb;
        let panel = cx.weak_entity();
        div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(content.when(last.is_some(), |d| d.pr(px(10.))))
            .on_children_prepainted(move |_, _, cx| {
                let current = Thumb::read(&scroll);
                if last != current {
                    let panel = panel.clone();
                    cx.defer(move |cx| {
                        let _ = panel.update(cx, |this, cx| {
                            this.scroll.thumb = current;
                            if current.is_none() {
                                this.scroll.release();
                            }
                            cx.notify();
                        });
                    });
                }
            })
            .when_some(self.thumb, |d, thumb| {
                let active = self.dragging();
                let base = crowbar_theme::mix(p.canvas, p.text, if active { 0.6 } else { 0.4 });
                let ink = crowbar_theme::ensure_contrast(base, p.canvas, if active { 4.5 } else { 3.1 });
                d.child(
                    div()
                        .id("quick-scroll")
                        .role(Role::ScrollBar)
                        .aria_label("Quick Settings controls")
                        .aria_numeric_value(f64::from(thumb.offset))
                        .aria_min_numeric_value(0.)
                        .aria_max_numeric_value(f64::from(thumb.hidden))
                        .debug_selector(|| "Quick Settings scroll track".into())
                        .absolute()
                        .right_0()
                        .top_0()
                        .bottom_0()
                        .w(px(10.))
                        .flex()
                        .justify_center()
                        .pt(thumb.top())
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|panel, event: &MouseDownEvent, w, cx| {
                                panel.drag = None;
                                w.focus(&panel.focus, cx);
                                panel.scroll.press(event.position.y);
                                cx.stop_propagation();
                                cx.notify();
                            }),
                        )
                        .child(
                            div()
                                .w(px(if active { 6. } else { 4. }))
                                .h(thumb.height())
                                .rounded_full()
                                .bg(rgb(ink)),
                        ),
                )
            })
    }
}
