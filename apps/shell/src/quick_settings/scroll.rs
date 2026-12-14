// SPDX-License-Identifier: MIT

use super::QuickSettingsPopover;
use crate::theme::Palette;
use gpui::{prelude::*, *};

#[derive(Clone, Copy, PartialEq)]
pub(super) struct Thumb {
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

impl QuickSettingsPopover {
    fn grab_thumb(&mut self, event: &MouseDownEvent, w: &mut Window, cx: &mut Context<Self>) {
        let Some(thumb) = Thumb::read(&self.scroll) else { return };
        let distance = event.position.y - self.scroll.bounds().top() - thumb.top();
        self.drag = None;
        w.focus(&self.focus, cx);
        if (px(0.)..=thumb.height()).contains(&distance) {
            self.scroll_grab = Some(distance);
        } else {
            let page = if distance < px(0.) {
                -thumb.visible
            } else {
                thumb.visible
            };
            let offset = (thumb.offset + page).clamp(px(0.), thumb.hidden);
            self.scroll.set_offset(point(px(0.), -offset));
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn move_thumb(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        if let Some(grab) = self.scroll_grab
            && let Some(thumb) = Thumb::read(&self.scroll)
            && event.pressed_button == Some(MouseButton::Left)
        {
            let top = event.position.y - self.scroll.bounds().top() - grab;
            self.scroll
                .set_offset(point(px(0.), -thumb.hidden * (top / thumb.travel()).clamp(0., 1.)));
        } else {
            self.scroll_grab = None;
        }
        cx.stop_propagation();
        cx.notify();
    }

    pub(super) fn scroll_area(&self, content: Stateful<Div>, p: Palette, cx: &Context<Self>) -> Div {
        let scroll = self.scroll.clone();
        let last = self.thumb;
        let panel = cx.weak_entity();
        div()
            .relative()
            .flex()
            .flex_col()
            .min_h_0()
            .child(content)
            .on_children_prepainted(move |_, _, cx| {
                let current = Thumb::read(&scroll);
                if last != current {
                    let panel = panel.clone();
                    cx.defer(move |cx| {
                        let _ = panel.update(cx, |this, cx| {
                            this.thumb = current;
                            if current.is_none() {
                                this.scroll_grab = None;
                            }
                            cx.notify();
                        });
                    });
                }
            })
            .when_some(self.thumb, |d, thumb| {
                let active = self.scroll_grab.is_some();
                d.pr(px(10.)).child(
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
                        .on_mouse_down(MouseButton::Left, cx.listener(Self::grab_thumb))
                        .child(
                            div()
                                .w(px(if active { 6. } else { 4. }))
                                .h(thumb.height())
                                .rounded_full()
                                .bg(rgba((p.text << 8) | if active { 0x99 } else { 0x65 })),
                        ),
                )
            })
    }
}
